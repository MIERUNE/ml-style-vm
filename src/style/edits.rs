//! Atomic edits to style layers and their drawing order.
use super::{
    CompiledLayers, Diagnostic, DiagnosticCode, Key, Layer, LayerCompiler, Layout, Paint, PropertyName, Severity,
    StyleCompiler,
    compatibility::LayerInput,
    compiler::{LayoutGroups, Previous, Target, Uncompiled},
    incremental::Reuse,
    programs::{Programs, Syntax},
    validation,
};
use crate::{
    Errors,
    hash::{HashMap, HashSet},
    source::{Source, SourceMetadata},
};
use alloc::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::Value as J;

mod defaults;
mod membership;
mod order;
#[cfg(test)]
mod tests;

/// One operation in a [`LayerEditor::apply_edits`] batch.
///
/// Prefer the constructors ([`LayerEdit::paint`], [`LayerEdit::layout`], [`LayerEdit::filter`],
/// [`LayerEdit::zoom_range`]) when passing typed [`Paint`]/[`Layout`] keys or plain Rust literals
/// without wrapping them in `serde_json::json!`.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum LayerEdit<'a> {
    /// Set a layout property.
    Layout {
        /// ID of the layer to edit.
        id: &'a str,
        /// Layout property name, such as `visibility`.
        property: &'a str,
        /// Literal or expression. JSON null removes the declaration.
        value: J,
    },
    /// Set a paint property.
    Paint {
        /// ID of the layer to edit.
        id: &'a str,
        /// Paint property name, such as `fill-color` or `line-width-transition`.
        property: &'a str,
        /// Literal or expression. JSON null removes the declaration.
        value: J,
    },
    /// Replace a layer filter.
    Filter {
        /// ID of the layer to edit.
        id: &'a str,
        /// Filter expression or legacy filter. JSON null removes the filter.
        filter: J,
    },
    /// Replace both zoom bounds.
    ///
    /// Unlike MapLibre GL JS `setLayerZoomRange`, where `null`/`undefined` keeps
    /// the existing bound, `None` removes that bound.
    ZoomRange {
        /// ID of the layer to edit.
        id: &'a str,
        /// Inclusive minimum zoom in `0..=24`. Use `None` to remove this bound.
        min: Option<f64>,
        /// Exclusive maximum zoom in `0..=24`. Use `None` to remove this bound.
        max: Option<f64>,
    },
    /// Insert a complete, non-ref declaration. Validate it against final sources and defaults.
    AddLayer {
        /// Layer object with a unique string ID.
        layer: J,
        /// Existing anchor, or append at the top.
        before: Option<&'a str>,
    },
    /// Remove a layer. Re-adding the same ID creates a new identity.
    RemoveLayer {
        /// Current layer ID.
        id: &'a str,
    },
    /// Register metadata from a source using [`LayerEdit::add_source`].
    #[non_exhaustive]
    AddSource {
        /// New source ID.
        id: &'a str,
        /// Information used to validate dependent layers.
        metadata: SourceMetadata,
    },
    /// Unregister a source after removing its consumers in this batch.
    RemoveSource {
        /// Current source ID.
        id: &'a str,
    },
    /// Move an existing layer before another layer, or to the top.
    /// Moving a layer before itself leaves it in place.
    MoveLayer {
        /// ID of the layer to move.
        id: &'a str,
        /// Anchor ID in the current batch order. `None` appends the layer.
        before: Option<&'a str>,
    },
    /// Declare or replace a global state default, including an explicit JSON null.
    SetStateDefault {
        /// Global state key.
        key: &'a str,
        /// Literal value of the default.
        value: J,
    },
    /// Remove the declaration, independently of any runtime override.
    RemoveStateDeclaration {
        /// Global state key.
        key: &'a str,
    },
}

fn resolve_property<'a, K: Key>(property: impl PropertyName<'a, K>) -> &'a str {
    match property.resolve() {
        Ok(key) => key.name(),
        Err(raw) => raw,
    }
}

impl<'a> LayerEdit<'a> {
    /// Set a paint property using a typed [`Paint`] key or JSON property name and any JSON-convertible value.
    ///
    /// ```
    /// use ml_style_vm::style::{LayerEdit, Paint};
    /// use serde_json::json;
    ///
    /// let _ = LayerEdit::paint("roads", Paint::LineColor, "red");
    /// let _ = LayerEdit::paint("roads", "line-width", 3.0);
    /// let _ = LayerEdit::paint("roads", Paint::LineWidth, json!(["interpolate", ["linear"], ["zoom"], 10, 1, 16, 8]));
    /// ```
    pub fn paint(id: &'a str, property: impl PropertyName<'a, Paint>, value: impl Into<J>) -> Self {
        Self::Paint { id, property: resolve_property(property), value: value.into() }
    }

    /// Set a layout property using a typed [`Layout`] key or JSON property name and any JSON-convertible value.
    pub fn layout(id: &'a str, property: impl PropertyName<'a, Layout>, value: impl Into<J>) -> Self {
        Self::Layout { id, property: resolve_property(property), value: value.into() }
    }

    /// Replace a layer filter. Pass `serde_json::Value::Null` to remove the filter.
    pub fn filter(id: &'a str, filter: impl Into<J>) -> Self {
        Self::Filter { id, filter: filter.into() }
    }

    /// Replace both zoom bounds. `None` removes that bound.
    pub fn zoom_range(id: &'a str, min: Option<f64>, max: Option<f64>) -> Self {
        Self::ZoomRange { id, min, max }
    }

    /// Register metadata from a [`crate::source::Source`] without borrowing its payload
    /// for the lifetime of the edit. Returns `None` for unsupported source types.
    /// The host keeps the source and publishes it only after the batch succeeds.
    pub fn add_source(id: &'a str, source: &Source) -> Option<Self> {
        let metadata = match source {
            Source::Vector(_) => SourceMetadata::Vector,
            Source::Raster(_) => SourceMetadata::Raster,
            Source::RasterDem(_) => SourceMetadata::RasterDem,
            Source::Image(_) => SourceMetadata::Image,
            Source::GeoJson(s) => SourceMetadata::GeoJson { line_metrics: s.options.line_metrics },
            Source::Unsupported(_) => return None,
        };
        Some(Self::AddSource { id, metadata })
    }

    /// Unregister a source of any type. No layer may reference it in the final revision.
    pub fn remove_source(id: &'a str) -> Self {
        Self::RemoveSource { id }
    }

    /// Insert a declaration before an existing layer, or at the top.
    pub fn add_layer(layer: J, before: Option<&'a str>) -> Self {
        Self::AddLayer { layer, before }
    }

    /// Remove a layer by its current ID.
    pub fn remove_layer(id: &'a str) -> Self {
        Self::RemoveLayer { id }
    }

    /// Move a layer without recompiling its declarations.
    pub fn move_layer(id: &'a str, before: Option<&'a str>) -> Self {
        Self::MoveLayer { id, before }
    }

    /// Set a declared default. Use [`Self::remove_state_declaration`] to delete it.
    pub fn set_state_default(key: &'a str, value: impl Into<J>) -> Self {
        Self::SetStateDefault { key, value: value.into() }
    }

    /// Remove a declared default.
    pub fn remove_state_declaration(key: &'a str) -> Self {
        Self::RemoveStateDeclaration { key }
    }
}

/// Read-only results of an edit batch. Layer indices are unique and in final
/// drawing order, except [Self::removed] which refers to the previous revision.
///
/// ```compile_fail
/// let mut changes = ml_style_vm::style::LayerChanges::default();
/// changes.removed.clear();
/// ```
#[derive(Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerChanges {
    /// Previous positions, with usize::MAX for insertions. Empty for an unchanged
    /// order or an empty result. Prefer [Self::previous_index] for lookup.
    /// A pure move changes no declaration. It can still change group leaders.
    previous_indices: Vec<usize>,
    removed: Vec<usize>,
    inserted: Vec<usize>,
    added_sources: Vec<String>,
    removed_sources: Vec<String>,
    changed_defaults: Vec<String>,
    edited: Vec<usize>,
    affected: Vec<usize>,
    filter_edited: Vec<usize>,
    layout_edited: Vec<usize>,
    paint_edited: Vec<usize>,
    paint_properties: Vec<(usize, String)>,
    zoom_edited: Vec<usize>,
}

impl LayerChanges {
    /// Positions in the previous revision that lost their layer identity.
    pub fn removed(&self) -> &[usize] {
        &self.removed
    }

    /// Positions in the final revision with a new layer identity.
    pub fn inserted(&self) -> &[usize] {
        &self.inserted
    }

    /// Source IDs introduced in this revision, sorted by name. A replacement
    /// appears in both source lists even if its metadata is identical.
    pub fn added_sources(&self) -> &[String] {
        &self.added_sources
    }

    /// Previous source IDs removed by this batch, sorted by name.
    pub fn removed_sources(&self) -> &[String] {
        &self.removed_sources
    }

    /// Added, changed or removed default keys, sorted by name. A declared null
    /// is distinct from a missing declaration.
    pub fn changed_defaults(&self) -> &[String] {
        &self.changed_defaults
    }

    /// Layers recompiled for declaration changes or a changed default binding.
    pub fn edited(&self) -> &[usize] {
        &self.edited
    }

    /// Edited layers and any peers whose layout or zoom group may have changed.
    ///
    /// Layout, filter and zoom edits include peers in the old and new layout groups.
    /// A hash collision can add extra peers. A paint-only edit adds no peers on its own,
    /// but a renderer may still need to rebuild shared geometry or attributes if the
    /// edited paint now depends on feature data.
    pub fn affected(&self) -> &[usize] {
        &self.affected
    }

    /// Layers whose filter declaration or default binding changed.
    pub fn filter_edited(&self) -> &[usize] {
        &self.filter_edited
    }

    /// Layers whose layout declarations or default bindings changed.
    pub fn layout_edited(&self) -> &[usize] {
        &self.layout_edited
    }

    /// Layers whose paint declarations or default bindings changed.
    pub fn paint_edited(&self) -> &[usize] {
        &self.paint_edited
    }

    /// Paint names changed on a surviving layer, in lexical order without duplicates.
    /// Use the final layer index. Includes removed declarations, transition names
    /// (with the `-transition` suffix) and properties reading a changed state default.
    /// Incomplete layers conservatively report all their paint values on default edits.
    /// Inserted layers need fresh evaluation and have no previous properties to compare.
    pub fn changed_paint_properties(&self, index: usize) -> impl Iterator<Item = &str> {
        let start = self.paint_properties.partition_point(|(i, _)| *i < index);
        self.paint_properties[start..].iter().take_while(move |(i, _)| *i == index).map(|(_, name)| name.as_str())
    }

    /// Edited layers whose zoom range changed.
    pub fn zoom_edited(&self) -> &[usize] {
        &self.zoom_edited
    }

    /// Whether the final layer sequence differs by identity or drawing order.
    /// Removing the last layer or replacing a layer under the same ID counts.
    /// Source-only edits and moves that cancel each other do not count.
    pub fn order_changed(&self) -> bool {
        !self.previous_indices.is_empty() || !self.removed.is_empty()
    }

    /// Map a valid final layer index to its position before the batch.
    pub fn previous_index(&self, index: usize) -> Option<usize> {
        if !self.order_changed() {
            Some(index)
        } else {
            self.previous_indices.get(index).copied().filter(|&old| old != usize::MAX)
        }
    }

    /// Whether `index` had only paint changes (no filter, layout or zoom range edits).
    pub fn is_paint_only(&self, index: usize) -> bool {
        self.paint_edited.binary_search(&index).is_ok()
            && self.filter_edited.binary_search(&index).is_err()
            && self.layout_edited.binary_search(&index).is_err()
            && self.zoom_edited.binary_search(&index).is_err()
    }
}

#[derive(Clone)]
struct Definition {
    json: Arc<str>,
    fingerprint: u64,
}

#[cold]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn error(code: DiagnosticCode, path: impl Into<String>, message: impl Into<String>) -> Diagnostic {
    Diagnostic { severity: Severity::Error, code, path: path.into(), message: message.into() }
}

#[cold]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn at(i: usize, field: &str, message: impl Into<String>) -> Errors<Diagnostic> {
    vec![error(DiagnosticCode::Structure, format!("layers[{i}].{field}"), message)].into()
}

#[derive(Default)]
pub(super) struct Touched {
    // Refresh bindings without promoting existing lenient fallbacks into new errors.
    pub(super) rebind_filter: bool,
    pub(super) rebind_layout: bool,
    pub(super) rebind_paint: bool,
    pub(super) filter: bool,
    pub(super) layout: BTreeSet<String>,
    pub(super) paint: BTreeSet<String>,
}

impl Touched {
    fn contains(&self, target: Target<'_>) -> bool {
        match target {
            Target::Filter => self.filter,
            Target::Layout(name) => self.layout.contains(name),
            Target::Paint(name) => self.paint.contains(name),
        }
    }
}

const STORED_FIELDS: [&str; 9] =
    ["id", "type", "source", "source-layer", "filter", "layout", "paint", "minzoom", "maxzoom"];

// Serialize in the same order for parsed and edited layers. Definition equality
// compares these bytes, including the order of nested object keys.
struct StoredFields<'a> {
    layer: &'a J,
    parent: Option<&'a J>,
}

impl serde_core::Serialize for StoredFields<'_> {
    fn serialize<S: serde_core::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde_core::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        for key in STORED_FIELDS {
            if let Some(value) = super::inherited(self.layer, self.parent, key) {
                map.serialize_entry(key, value)?;
            }
        }
        map.end()
    }
}

impl Definition {
    /// Bound the whole declaration before recursive serialization, including extensions.
    fn new(i: usize, layer: &J, parent: Option<&J>) -> Result<Self, Errors<Diagnostic>> {
        if !crate::fits_depth(layer, 1) || parent.is_some_and(|p| !crate::fits_depth(p, 1)) {
            let field = if parent.is_some() { "ref" } else { "id" };
            return Err(at(i, field, "Layer exceeds the JSON nesting limit."));
        }
        Ok(Self::from_bounded(layer, parent))
    }

    /// Both declarations must fit the nesting limit, as [`new`](Self::new) checks.
    fn from_bounded(layer: &J, parent: Option<&J>) -> Self {
        let fingerprint = LayoutGroups::fingerprint(LayerInput::new(layer, parent));
        // Metadata and extensions are immutable across layer edits; omit them from stored JSON.
        let json = serde_json::to_string(&StoredFields { layer, parent }).expect("layer fields are JSON values");
        Self { json: json.into(), fingerprint }
    }

    fn decode(&self, i: usize) -> Result<J, Errors<Diagnostic>> {
        self.json.parse().map_err(|e: serde_json::Error| at(i, "id", e.to_string()))
    }
}

/// A compiled, reorderable layer list with compact declarations for subsequent edits.
/// Source data is never retained. Clones share programs and declarations until edited.
/// Use [`StyleCompiler`] for changing source options and inherited declarations.
///
/// ```
/// use ml_style_vm::style::{LayerEdit, LayerEditor};
/// use serde_json::json;
///
/// let mut editor = LayerEditor::new(&json!({"layers": [
///     {"id": "roads", "type": "line", "source": "s"},
///     {"id": "labels", "type": "symbol", "source": "s"}
/// ]}))?;
/// let changes = editor.apply_edits([
///     LayerEdit::Filter { id: "roads", filter: json!(["==", "class", "primary"]) },
///     LayerEdit::Layout { id: "labels", property: "visibility", value: json!("none") },
///     LayerEdit::ZoomRange { id: "roads", min: Some(8.), max: None },
/// ])?;
/// assert_eq!(changes.edited(), [0, 1]);
/// assert_eq!(editor.layers()[0].min_zoom(), 8.);
/// # Ok::<(), ml_style_vm::Errors<ml_style_vm::style::Diagnostic>>(())
/// ```
#[derive(Clone)]
pub struct LayerEditor {
    ids: Arc<HashMap<String, usize>>,
    sources: Arc<HashMap<String, J>>,
    compiler: Arc<LayerCompiler<'static>>,
    readers: defaults::Readers,
    definitions: Vec<Definition>,
    uncompiled: Vec<Uncompiled>,
    members: HashMap<u64, Vec<usize>>,
    layers: CompiledLayers,
    cache: Option<Arc<StyleCompiler>>,
}

struct Prepared {
    sources: HashMap<String, J>,
    ids: HashMap<String, usize>,
    definitions: Vec<Definition>,
    members: HashMap<u64, Vec<usize>>,
}

// Touched declarations control lenient validation. Only the final differences
// control change reporting and which layout groups need to be rebuilt.
struct PendingEdit {
    original: J,
    raw: J,
    touched: Touched,
}

struct StagedLayer {
    raw: J,
    // A peer included solely for regrouping has no edit.
    edit: Option<(Definition, Touched)>,
}

#[derive(Default)]
struct EditBatch {
    sources: Option<HashMap<String, J>>,
    touched_sources: BTreeSet<String>,
    compiler: Option<LayerCompiler<'static>>,
    layers: BTreeMap<usize, StagedLayer>,
    regroup: HashSet<u64>,
    changes: LayerChanges,
}

impl EditBatch {
    fn stage(&mut self, i: usize, old: &Definition, edit: PendingEdit) -> Result<(), Errors<Diagnostic>> {
        let PendingEdit { original, raw, touched } = edit;
        let def = Definition::new(i, &raw, None)?;
        if def.json == old.json {
            return Ok(());
        }
        let changed = |name: &str| raw.get(name).map(Syntax) != original.get(name).map(Syntax);
        let filter = changed("filter");
        let layout = changed("layout");
        let zoom = changed("minzoom") || changed("maxzoom");
        self.changes.edited.push(i);
        if filter {
            self.changes.filter_edited.push(i);
        }
        if layout {
            self.changes.layout_edited.push(i);
        }
        if changed("paint") {
            self.changes.paint_edited.push(i);
            for name in &touched.paint {
                if raw["paint"].get(name).map(Syntax) != original["paint"].get(name).map(Syntax) {
                    self.changes.paint_properties.push((i, name.clone()));
                }
            }
        }
        if zoom {
            self.changes.zoom_edited.push(i);
        }
        // A fingerprint collision must not suppress regrouping on a real change.
        if filter || layout || zoom || old.fingerprint != def.fingerprint {
            self.regroup.extend([old.fingerprint, def.fingerprint]);
        }
        self.layers.insert(i, StagedLayer { raw, edit: Some((def, touched)) });
        Ok(())
    }
}

struct CompiledBatch {
    layers: Vec<(usize, Layer, Uncompiled)>,
    cache: StyleCompiler,
}

impl LayerEditor {
    /// Compile the layers with the same property fallbacks as [`CompiledLayers::compile`].
    /// Requires unique string IDs, layer types and valid direct references. Inherited
    /// fields are frozen before editing, so a parent and its children can change independently.
    /// Use [`super::validate`] for whole-document validation.
    pub fn new(style: &J) -> Result<Self, Errors<Diagnostic>> {
        let compiler = LayerCompiler::new(style);
        let prepared = Self::prepare_definitions(style, &compiler)?;
        Ok(Self::finish(compiler, prepared))
    }

    pub(super) fn compile_lenient(style: &J, compiler: LayerCompiler<'_>) -> (CompiledLayers, Option<Self>) {
        match Self::prepare_definitions(style, &compiler) {
            Ok(prepared) => {
                let editor = Self::finish(compiler, prepared);
                (editor.layers().clone(), Some(editor))
            }
            Err(_) => (compiler.compile(), None),
        }
    }

    fn prepare_definitions(style: &J, compiler: &LayerCompiler<'_>) -> Result<Prepared, Errors<Diagnostic>> {
        let Some(raw) = style["layers"].as_array() else {
            return Err(vec![error(DiagnosticCode::Structure, "layers", "Expected an array of layers.")].into());
        };
        let mut ids = HashMap::with_capacity_and_hasher(raw.len(), Default::default());
        let mut definitions = Vec::with_capacity(raw.len());
        let mut members: HashMap<u64, Vec<usize>> = HashMap::default();
        for (i, layer) in raw.iter().enumerate() {
            let id = layer["id"].as_str().ok_or_else(|| at(i, "id", "Expected a layer ID."))?;
            if ids.insert(id.into(), i).is_some() {
                return Err(vec![error(
                    DiagnosticCode::DuplicateLayer,
                    format!("layers[{i}].id"),
                    format!("Duplicate layer ID {id:?}."),
                )]
                .into());
            }
            let parent = if layer.get("ref").is_some() {
                let Some(parent) =
                    compiler.parents.parent(layer).filter(|p| p.get("ref").is_none() && p["type"].is_string())
                else {
                    return Err(vec![error(
                        DiagnosticCode::InvalidReference,
                        format!("layers[{i}].ref"),
                        "Expected a direct layer reference.",
                    )]
                    .into());
                };
                Some(parent)
            } else {
                if !layer["type"].is_string() {
                    return Err(at(i, "type", "Expected a layer type."));
                }
                None
            };
            let def = if compiler.bounded {
                Definition::from_bounded(layer, parent)
            } else {
                Definition::new(i, layer, parent)?
            };
            members.entry(def.fingerprint).or_default().push(i);
            definitions.push(def);
        }
        // The declaration checks only need these options. Never clone source payloads.
        let mut sources = HashMap::default();
        if let Some(declared) = style["sources"].as_object() {
            for (id, source) in declared {
                if !source.is_null() {
                    sources.insert(
                        id.clone(),
                        serde_json::json!({
                            "type":source["type"].as_str(), "lineMetrics":source["lineMetrics"] == true
                        }),
                    );
                }
            }
        }
        Ok(Prepared { sources, ids, definitions, members })
    }

    pub(super) fn from_compiled(style: &J, compiler: LayerCompiler<'_>, layers: CompiledLayers) -> Option<Self> {
        let prepared = Self::prepare_definitions(style, &compiler).ok()?;
        debug_assert_eq!(layers.len(), prepared.definitions.len());
        let uncompiled = vec![Uncompiled::default(); layers.len()];
        Some(Self::finish_with(compiler, prepared, layers, uncompiled))
    }

    fn finish(compiler: LayerCompiler<'_>, prepared: Prepared) -> Self {
        let (layers, uncompiled) = compiler.compile_for_editor();
        Self::finish_with(compiler, prepared, layers, uncompiled)
    }

    fn finish_with(
        compiler: LayerCompiler<'_>,
        prepared: Prepared,
        layers: CompiledLayers,
        uncompiled: Vec<Uncompiled>,
    ) -> Self {
        let mut readers = defaults::Readers::default();
        for (i, layer) in layers.iter().enumerate() {
            readers.update(i, layer);
        }
        Self {
            readers,
            ids: Arc::new(prepared.ids),
            sources: Arc::new(prepared.sources),
            compiler: Arc::new(compiler.into_edit_context()),
            definitions: prepared.definitions,
            uncompiled,
            members: prepared.members,
            layers,
            cache: None,
        }
    }

    /// Current programs and group indices. Rebuild derived filter groups after a change
    /// with [`CompiledLayers::filter_groups_for_layers`].
    pub fn layers(&self) -> &CompiledLayers {
        &self.layers
    }

    /// Index of the layer with the given ID in [`Self::layers`].
    pub fn layer_index(&self, id: &str) -> Option<usize> {
        self.ids.get(id).copied()
    }

    /// Borrow the compiled layer with the given ID.
    pub fn layer(&self, id: &str) -> Option<&Layer> {
        self.layers.get(self.layer_index(id)?)
    }

    /// Set a single paint property using a typed [`Paint`] key or JSON property name.
    /// Pass `serde_json::Value::Null` to restore the default.
    pub fn set_paint_property<'a>(
        &mut self,
        id: &'a str,
        property: impl PropertyName<'a, Paint>,
        value: impl Into<J>,
    ) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::paint(id, property, value)])
    }

    /// Set a single layout property using a typed [`Layout`] key or JSON property name.
    /// Pass `serde_json::Value::Null` to restore the default.
    pub fn set_layout_property<'a>(
        &mut self,
        id: &'a str,
        property: impl PropertyName<'a, Layout>,
        value: impl Into<J>,
    ) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::layout(id, property, value)])
    }

    /// Replace a single layer filter. Pass `serde_json::Value::Null` to remove it.
    pub fn set_filter(&mut self, id: &str, filter: impl Into<J>) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::filter(id, filter)])
    }

    /// Replace both zoom bounds. `None` removes the corresponding bound (see [`LayerEdit::ZoomRange`]).
    pub fn set_zoom_range(
        &mut self,
        id: &str,
        min: Option<f64>,
        max: Option<f64>,
    ) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::zoom_range(id, min, max)])
    }

    /// Insert a non-ref layer, validating the entire declaration.
    pub fn add_layer(&mut self, layer: J, before: Option<&str>) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::add_layer(layer, before)])
    }

    /// Remove a layer by ID.
    pub fn remove_layer(&mut self, id: &str) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::remove_layer(id)])
    }

    /// Move an existing layer immediately before an anchor or to the top with `None`.
    pub fn move_layer(&mut self, id: &str, before: Option<&str>) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::move_layer(id, before)])
    }

    /// Apply operations in input order, validating and compiling each final declaration once.
    /// Later writes to the same field win. Invalid targets, properties or zoom bounds, or
    /// errors compiling the final layout, paint or filter, leave the entire revision unchanged.
    /// Empty batches and unchanged declarations return empty lists.
    pub fn apply_edits<'a>(
        &mut self,
        edits: impl IntoIterator<Item = LayerEdit<'a>>,
    ) -> Result<LayerChanges, Errors<Diagnostic>> {
        let batch = self.stage_edits(edits)?;
        let mut changes = if batch.layers.is_empty() && batch.compiler.is_none() && batch.sources.is_none() {
            batch.changes
        } else {
            let compiled = self.compile_batch(&batch)?;
            self.commit_batch(batch, compiled)
        };
        if changes.order_changed() {
            self.reorder(&mut changes);
        }
        if changes.order_changed() || !changes.changed_defaults.is_empty() {
            super::sort_paint_entries(&mut changes.paint_properties, |a, b| a < b);
            changes.paint_properties.dedup();
        }
        Ok(changes)
    }

    fn stage_edits<'a>(&self, edits: impl IntoIterator<Item = LayerEdit<'a>>) -> Result<EditBatch, Errors<Diagnostic>> {
        let mut pending = BTreeMap::new();
        let mut defaults = BTreeMap::new();
        // Keep declaration edits keyed by the original slot until validation succeeds.
        let mut membership = membership::Membership::new(self);
        let mut batch = EditBatch::default();
        for edit in edits {
            let id = match edit {
                LayerEdit::SetStateDefault { key, value } => {
                    defaults.insert(key, Some(value));
                    continue;
                }
                LayerEdit::RemoveStateDeclaration { key } => {
                    defaults.insert(key, None);
                    continue;
                }
                LayerEdit::AddSource { id, metadata } => {
                    membership.add_source(&mut batch, id, metadata)?;
                    continue;
                }
                LayerEdit::RemoveSource { id } => {
                    membership.remove_source(&mut batch, id)?;
                    continue;
                }
                LayerEdit::AddLayer { layer, before } => {
                    membership.add(layer, before, &mut pending)?;
                    continue;
                }
                LayerEdit::RemoveLayer { id } => {
                    pending.remove(&membership.remove(id)?);
                    continue;
                }
                LayerEdit::MoveLayer { id, .. }
                | LayerEdit::Layout { id, .. }
                | LayerEdit::Paint { id, .. }
                | LayerEdit::Filter { id, .. }
                | LayerEdit::ZoomRange { id, .. } => id,
            };
            let i = membership.lookup(id)?;
            if let LayerEdit::MoveLayer { before, .. } = edit {
                membership.move_layer(i, before)?;
                continue;
            }
            let layer = match pending.entry(i) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let raw = self.definitions[i].decode(i)?;
                    entry.insert(PendingEdit { original: raw.clone(), raw, touched: Touched::default() })
                }
            };
            edit.apply(i, self.layers.get(i), layer)?;
        }

        membership.stage(&mut batch, &mut pending)?;
        for (i, edit) in pending {
            batch.stage(i, &self.definitions[i], edit)?;
        }
        if !defaults.is_empty() {
            self.stage_defaults(defaults, &mut batch)?;
        }
        // Resolve splits and merges against the final declarations. Each bucket
        // is visited once and an edited layer always takes precedence over a peer.
        for key in &batch.regroup {
            if let Some(peers) = self.members.get(key) {
                for &i in peers {
                    if batch.changes.removed.binary_search(&i).is_ok() {
                        continue;
                    }
                    if let Entry::Vacant(entry) = batch.layers.entry(i) {
                        entry.insert(StagedLayer { raw: self.definitions[i].decode(i)?, edit: None });
                    }
                }
            }
        }
        batch.changes.affected = batch.layers.keys().copied().collect();
        Ok(batch)
    }

    fn compile_batch(&self, batch: &EditBatch) -> Result<CompiledBatch, Errors<Diagnostic>> {
        let mut errors = Vec::new();
        let mut next_cache = StyleCompiler::new();
        let empty = StyleCompiler::new();
        let mut programs = Programs::default();
        let compiler = batch.compiler.as_ref().unwrap_or(&self.compiler);
        let cache = if batch.compiler.is_some() { &empty } else { self.cache.as_deref().unwrap_or(&empty) };
        programs.reuse = Some(Reuse::fixed_state(cache, &mut next_cache));
        let mut groups = LayoutGroups::default();
        let mut next = Vec::with_capacity(batch.layers.len());
        for (&i, StagedLayer { raw, edit }) in &batch.layers {
            if i >= self.layers.len() {
                let index = batch.changes.inserted[i - self.layers.len()];
                let (mut layer, failures) = compiler.compile_insert(raw, &mut programs, &mut |target, problem| {
                    errors.push(error(
                        DiagnosticCode::Compilation,
                        format!("layers[{index}].{target}{}", problem.path),
                        problem.message,
                    ));
                });
                validation::check_insert(
                    index,
                    raw,
                    &layer,
                    batch.sources.as_ref().unwrap_or(&self.sources),
                    &mut errors,
                );
                groups.assign(i, LayerInput::new(raw, None), &mut layer, false);
                next.push((i, layer, failures));
                continue;
            }
            let old = &self.layers[i];
            let (mut layer, failures) = if let Some((_, mark)) = edit {
                let previous = Previous {
                    old,
                    touched: mark,
                    uncompiled: self.uncompiled[i],
                    changed_defaults: &batch.changes.changed_defaults,
                };
                let (layer, failures) = compiler.compile_edit(raw, previous, &mut programs, &mut |target, problem| {
                    if mark.contains(target) {
                        errors.push(error(
                            DiagnosticCode::Compilation,
                            format!("layers[{i}].{target}{}", problem.path),
                            problem.message,
                        ));
                    }
                });
                validation::check_edit(i, raw, &layer, mark, &mut errors);
                (layer, failures)
            } else {
                (old.clone(), self.uncompiled[i])
            };
            // Every move marks both fingerprints, so the old one suffices here.
            if batch.regroup.contains(&self.definitions[i].fingerprint) {
                groups.assign(i, LayerInput::new(raw, None), &mut layer, false);
            } else {
                layer.layout_group_index = old.layout_group_index;
                layer.layout_zoom_group_index = old.layout_zoom_group_index;
            }
            next.push((i, layer, failures));
        }
        if !errors.is_empty() {
            return Err(errors.into());
        }
        drop(programs);
        Ok(CompiledBatch { layers: next, cache: next_cache })
    }

    // This is the only phase that mutates the editor. Nothing here can reject the batch.
    fn commit_batch(&mut self, batch: EditBatch, compiled: CompiledBatch) -> LayerChanges {
        if let Some(sources) = batch.sources {
            self.sources = Arc::new(sources);
        }
        if let Some(compiler) = batch.compiler {
            self.compiler = Arc::new(compiler);
            self.cache = None;
        }
        if compiled.cache.cached_expressions() > 0 {
            self.cache = Some(Arc::new(compiled.cache));
        }
        for (i, layer, failures) in compiled.layers {
            if batch.layers[&i].edit.is_some() {
                self.readers.update(i, &layer);
            }
            if i == self.layers.len() {
                self.layers.0.push(layer);
                self.uncompiled.push(failures);
            } else {
                self.layers.0[i] = layer;
                self.uncompiled[i] = failures;
            }
        }
        for (i, staged) in batch.layers {
            let Some((def, _)) = staged.edit else { continue };
            if i == self.definitions.len() {
                self.members.entry(def.fingerprint).or_default().push(i);
                self.definitions.push(def);
                continue;
            }
            if self.definitions[i].fingerprint != def.fingerprint {
                self.members.entry(def.fingerprint).or_default().push(i);
            }
            self.definitions[i] = def;
        }
        // Compact each group only once, including when all its members moved.
        for key in batch.regroup {
            let peers = self.members.get_mut(&key).unwrap();
            peers.retain(|&j| self.definitions[j].fingerprint == key);
            if peers.is_empty() {
                self.members.remove(&key);
            }
        }
        batch.changes
    }
}

impl LayerEdit<'_> {
    fn apply(self, i: usize, layer: Option<&Layer>, pending: &mut PendingEdit) -> Result<(), Errors<Diagnostic>> {
        let PendingEdit { raw, touched, .. } = pending;
        fn set(obj: &mut J, key: &str, value: J) {
            if value.is_null() {
                if let Some(map) = obj.as_object_mut() {
                    map.shift_remove(key);
                }
            } else {
                obj[key] = value;
            }
        }
        let set_property = |raw: &mut J, section: &str, property: &str, value: J| {
            if !raw[section].is_null() && !raw[section].is_object() {
                return Err(at(i, section, "Expected a property object."));
            }
            let clearing = value.is_null();
            if !clearing || raw.get(section).is_some() {
                set(&mut raw[section], property, value);
                if clearing && raw[section].as_object().is_some_and(|m| m.is_empty()) {
                    raw.as_object_mut().unwrap().shift_remove(section);
                }
            }
            Ok(())
        };
        match self {
            Self::AddLayer { .. }
            | Self::RemoveLayer { .. }
            | Self::AddSource { .. }
            | Self::RemoveSource { .. }
            | Self::MoveLayer { .. }
            | Self::SetStateDefault { .. }
            | Self::RemoveStateDeclaration { .. } => {
                unreachable!("order and state were staged separately")
            }
            Self::Layout { property, value, .. } => {
                if layer.is_some_and(|l| l.layout_properties().get(property).is_none()) {
                    return Err(at(i, "layout", format!("Unknown layout property {property:?}.")));
                }
                set_property(raw, "layout", property, value)?;
                touched.layout.insert(property.into());
            }
            Self::Paint { property, value, .. } => {
                if layer.is_some_and(|l| {
                    l.paint_properties().get(property).is_none()
                        && !validation::paint_transition(l.layer_type().name(), property)
                }) {
                    return Err(at(i, "paint", format!("Unknown paint property {property:?}.")));
                }
                set_property(raw, "paint", property, value)?;
                touched.paint.insert(property.into());
            }
            Self::Filter { filter, .. } => {
                set(raw, "filter", filter);
                touched.filter = true;
            }
            Self::ZoomRange { min, max, .. } => {
                for (name, bound) in [("minzoom", min), ("maxzoom", max)] {
                    if let Some(z) = bound {
                        validation::check_layer_zoom(i, name, Some(z)).map_err(|e| vec![e])?;
                    }
                    set(raw, name, J::from(bound));
                }
            }
        }
        Ok(())
    }
}
