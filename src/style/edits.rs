//! Atomic edits to a fixed set of style layers.
use super::{
    CompiledLayers, Diagnostic, DiagnosticCode, Key, Layer, LayerCompiler, Layout, Paint, PropertyName, Severity,
    StyleCompiler, compatibility::LayerInput, compiler::LayoutGroups, incremental::Reuse, programs::Programs,
    validation,
};
use crate::{Errors, hash::HashMap};
use alloc::collections::{BTreeMap, BTreeSet, btree_map::Entry};
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::Value as J;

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
}

/// Indices into [`LayerEditor::layers`] in original drawing order, without duplicates.
#[derive(Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerChanges {
    /// Declarations that changed and were recompiled.
    pub edited: Vec<usize>,
    /// Indices whose compiled declaration or layout/zoom group index changed.
    ///
    /// - For layout, filter, or zoom-range edits, layout-group membership can change, so `affected`
    ///   includes the edited layers and every peer in their old and new layout groups (a hash
    ///   collision may include additional peers).
    /// - For paint-only edits, layout and zoom groups do not change, so **unedited peers sharing
    ///   the same layout group are not included in `affected`** (unless another edit in the same
    ///   batch touched layout, filter, or zoom bounds for that group). Renderers that share geometry
    ///   or attribute buckets across a layout group must inspect the group of each layer in `edited`
    ///   when deciding whether shared buckets need rebuilding (for example, when a constant paint
    ///   property becomes feature- or geometry-dependent).
    pub affected: Vec<usize>,
}

struct Context {
    ids: HashMap<String, usize>,
    compiler: LayerCompiler<'static>,
}

#[derive(Clone)]
struct Definition {
    json: Arc<str>,
    fingerprint: u64,
}

fn error(code: DiagnosticCode, path: impl Into<String>, message: impl Into<String>) -> Diagnostic {
    Diagnostic { severity: Severity::Error, code, path: path.into(), message: message.into() }
}

fn at(i: usize, field: &str, message: impl Into<String>) -> Errors<Diagnostic> {
    vec![error(DiagnosticCode::Structure, format!("layers[{i}].{field}"), message)].into()
}

#[derive(Default)]
struct Touched {
    filter: bool,
    layout: BTreeSet<String>,
    paint: BTreeSet<String>,
    zoom: bool,
}

const STORED_FIELDS: [&str; 9] =
    ["id", "type", "source", "source-layer", "filter", "layout", "paint", "minzoom", "maxzoom"];

impl Definition {
    fn new(i: usize, raw: &J) -> Result<Self, Errors<Diagnostic>> {
        // Bound the whole declaration before recursive serialization, including extensions.
        if crate::check_depth(raw, 1).is_err() {
            return Err(at(i, "id", "Layer exceeds the JSON nesting limit."));
        }
        let fingerprint = LayoutGroups::fingerprint(LayerInput::new(raw, None));
        // Metadata and extensions are immutable across layer edits; omit them from stored JSON.
        let mut compact = serde_json::Map::new();
        if let Some(fields) = raw.as_object() {
            for key in STORED_FIELDS {
                if let Some(value) = fields.get(key) {
                    compact.insert(key.into(), value.clone());
                }
            }
        }
        Ok(Self { json: J::Object(compact).to_string().into(), fingerprint })
    }

    fn decode(&self, i: usize) -> Result<J, Errors<Diagnostic>> {
        self.json.parse().map_err(|e: serde_json::Error| at(i, "id", e.to_string()))
    }
}

/// A compiled, fixed-order layer list with compact declarations for subsequent edits.
/// Source data is never retained. Clones share programs and declarations until edited.
/// Use [`StyleCompiler`] for document changes such as adding layers or changing state defaults.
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
/// assert_eq!(changes.edited, [0, 1]);
/// assert_eq!(editor.layers()[0].min_zoom(), 8.);
/// # Ok::<(), ml_style_vm::Errors<ml_style_vm::style::Diagnostic>>(())
/// ```
#[derive(Clone)]
pub struct LayerEditor {
    context: Arc<Context>,
    definitions: Vec<Definition>,
    uncompiled: Vec<u8>,
    members: HashMap<u64, Vec<usize>>,
    layers: CompiledLayers,
    cache: Option<Arc<StyleCompiler>>,
}

impl LayerEditor {
    /// Compile the layers with the same property fallbacks as [`CompiledLayers::compile`].
    /// Requires unique string IDs, layer types and valid direct references. Inherited
    /// fields are frozen before editing, so a parent and its children can change independently.
    /// Use [`super::validate`] for whole-document validation.
    pub fn new(style: &J) -> Result<Self, Errors<Diagnostic>> {
        let Some(raw) = style["layers"].as_array() else {
            return Err(vec![error(DiagnosticCode::Structure, "layers", "Expected an array of layers.")].into());
        };
        let compiler = LayerCompiler::new(style);
        let mut ids = HashMap::default();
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
            let mut expanded;
            let raw = if layer.get("ref").is_some() {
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
                if crate::check_depth(layer, 1).is_err() || crate::check_depth(parent, 1).is_err() {
                    return Err(at(i, "ref", "Layer exceeds the JSON nesting limit."));
                }
                expanded = layer.clone();
                expanded.as_object_mut().unwrap().remove("ref");
                for (key, value) in parent.as_object().unwrap() {
                    if super::compatibility::inherits(key) {
                        expanded[key] = value.clone();
                    }
                }
                &expanded
            } else {
                layer
            };
            if !raw["type"].is_string() {
                return Err(at(i, "type", "Expected a layer type."));
            }
            let def = Definition::new(i, raw)?;
            members.entry(def.fingerprint).or_default().push(i);
            definitions.push(def);
        }
        let (layers, uncompiled) = compiler.compile_for_editor();
        let context = Arc::new(Context { ids, compiler: compiler.into_edit_context() });
        Ok(Self { context, definitions, uncompiled, members, layers, cache: None })
    }

    /// Current programs and group indices. Rebuild derived filter groups after a change.
    pub fn layers(&self) -> &CompiledLayers {
        &self.layers
    }

    /// Drawing-order index of the layer with the given ID, if present.
    pub fn index_of(&self, id: &str) -> Option<usize> {
        self.context.ids.get(id).copied()
    }

    /// Compiled layer with the given ID, if present.
    pub fn layer(&self, id: &str) -> Option<&Layer> {
        self.index_of(id).map(|i| &self.layers[i])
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

    /// Replace both zoom bounds on a single layer. `None` removes that bound.
    pub fn set_layer_zoom_range(
        &mut self,
        id: &str,
        min: Option<f64>,
        max: Option<f64>,
    ) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::zoom_range(id, min, max)])
    }

    /// Apply operations in input order, validating and compiling each final declaration once.
    /// Later writes to the same field win. Invalid targets, properties or zoom bounds, or
    /// errors compiling the final layout, paint or filter, leave the entire revision unchanged.
    /// Empty batches and unchanged declarations return empty lists.
    pub fn apply_edits<'a>(
        &mut self,
        edits: impl IntoIterator<Item = LayerEdit<'a>>,
    ) -> Result<LayerChanges, Errors<Diagnostic>> {
        let mut pending = BTreeMap::new();
        let mut touched: HashMap<usize, Touched> = HashMap::default();
        for edit in edits {
            let id = match &edit {
                LayerEdit::Layout { id, .. }
                | LayerEdit::Paint { id, .. }
                | LayerEdit::Filter { id, .. }
                | LayerEdit::ZoomRange { id, .. } => *id,
            };
            let Some(&i) = self.context.ids.get(id) else {
                return Err(vec![error(DiagnosticCode::Structure, "layers", format!("Unknown layer {id:?}."))].into());
            };
            let raw = match pending.entry(i) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(self.definitions[i].decode(i)?),
            };
            let mark = touched.entry(i).or_default();
            match &edit {
                LayerEdit::Filter { .. } => mark.filter = true,
                LayerEdit::Layout { property, .. } => {
                    mark.layout.insert((*property).into());
                }
                LayerEdit::Paint { property, .. } => {
                    mark.paint.insert((*property).into());
                }
                LayerEdit::ZoomRange { .. } => mark.zoom = true,
            }
            edit.apply(i, &self.layers[i], raw)?;
        }

        let mut updates = BTreeMap::new();
        for (&i, raw) in &pending {
            let def = Definition::new(i, raw)?;
            if def.json != self.definitions[i].json {
                updates.insert(i, def);
            }
        }
        if updates.is_empty() {
            return Ok(LayerChanges::default());
        }
        pending.retain(|i, _| updates.contains_key(i));
        // Resolve every split and merge against the final batch, in global layer order.
        // Visit each old/new bucket once, even when many edits share a layout.
        // Paint-only edits do not affect layout or zoom groups.
        let mut visited = crate::hash::HashSet::default();
        for (&i, def) in &updates {
            let mark = &touched[&i];
            if !mark.filter
                && mark.layout.is_empty()
                && !mark.zoom
                && self.definitions[i].fingerprint == def.fingerprint
            {
                continue;
            }
            for key in [self.definitions[i].fingerprint, def.fingerprint] {
                if visited.insert(key)
                    && let Some(peers) = self.members.get(&key)
                {
                    for &j in peers {
                        if let Entry::Vacant(entry) = pending.entry(j) {
                            entry.insert(self.definitions[j].decode(j)?);
                        }
                    }
                }
            }
        }

        let mut errors = Vec::new();
        let mut next_cache = StyleCompiler::new();
        let empty = StyleCompiler::new();
        let mut programs = Programs::default();
        programs.reuse = Some(Reuse::fixed_state(self.cache.as_deref().unwrap_or(&empty), &mut next_cache));
        let mut groups = LayoutGroups::default();
        let mut next = Vec::with_capacity(pending.len());
        let mut next_uncompiled = Vec::with_capacity(updates.len());
        for (&i, raw) in &pending {
            let old = &self.layers[i];
            let mut layer = if updates.contains_key(&i) {
                let mark = &touched[&i];
                let (layer, bits) = self.context.compiler.compile_edit(
                    raw,
                    old,
                    mark.filter,
                    !mark.layout.is_empty(),
                    !mark.paint.is_empty(),
                    self.uncompiled[i],
                    &mut programs,
                    &mut |path, msg| {
                        let reported = (mark.filter && path.starts_with("filter"))
                            || mark.layout.iter().any(|k| path.starts_with(&format!("layout[{k:?}]")))
                            || mark.paint.iter().any(|k| path.starts_with(&format!("paint[{k:?}]")));
                        if reported {
                            errors.push(error(DiagnosticCode::Compilation, format!("layers[{i}].{path}"), msg));
                        }
                    },
                );
                validation::check_edit(i, raw, &layer, mark.filter, &mark.layout, &mark.paint, &mut errors);
                next_uncompiled.push((i, bits));
                layer
            } else {
                old.clone()
            };
            let regroup = visited.contains(&self.definitions[i].fingerprint)
                || updates.get(&i).is_some_and(|def| visited.contains(&def.fingerprint));
            if regroup {
                groups.assign(i, LayerInput::new(raw, None), &mut layer);
            } else {
                layer.layout_group_index = old.layout_group_index;
                layer.layout_zoom_group_index = old.layout_zoom_group_index;
            }
            next.push((i, layer));
        }
        if !errors.is_empty() {
            return Err(errors.into());
        }
        drop(programs);
        let changes =
            LayerChanges { edited: updates.keys().copied().collect(), affected: pending.keys().copied().collect() };
        if next_cache.cached_expressions() > 0 {
            self.cache = Some(Arc::new(next_cache));
        }
        for (i, bits) in next_uncompiled {
            self.uncompiled[i] = bits;
        }
        for (i, def) in updates {
            if self.definitions[i].fingerprint != def.fingerprint {
                self.members.entry(def.fingerprint).or_default().push(i);
            }
            self.definitions[i] = def;
        }
        // Compact each group only once, including when all its members moved.
        for key in visited {
            let peers = self.members.get_mut(&key).unwrap();
            peers.retain(|&j| self.definitions[j].fingerprint == key);
            if peers.is_empty() {
                self.members.remove(&key);
            }
        }
        for (i, layer) in next {
            self.layers.0[i] = layer;
        }
        Ok(changes)
    }
}

impl LayerEdit<'_> {
    fn apply(self, i: usize, layer: &Layer, raw: &mut J) -> Result<(), Errors<Diagnostic>> {
        fn set(obj: &mut J, key: &str, value: J) {
            if value.is_null() {
                if let Some(map) = obj.as_object_mut() {
                    map.shift_remove(key);
                }
            } else {
                obj[key] = value;
            }
        }
        match self {
            Self::Layout { property, value, .. } => {
                if layer.layout_properties().get(property).is_none() {
                    return Err(at(i, "layout", format!("Unknown layout property {property:?}.")));
                }
                if !raw["layout"].is_null() && !raw["layout"].is_object() {
                    return Err(at(i, "layout", "Expected a property object."));
                }
                if !value.is_null() || raw.get("layout").is_some() {
                    let clearing = value.is_null();
                    set(&mut raw["layout"], property, value);
                    if clearing && raw["layout"].as_object().is_some_and(|m| m.is_empty()) {
                        raw.as_object_mut().unwrap().shift_remove("layout");
                    }
                }
            }
            Self::Paint { property, value, .. } => {
                if layer.paint_properties().get(property).is_none()
                    && !validation::paint_transition(layer.layer_type().name(), property)
                {
                    return Err(at(i, "paint", format!("Unknown paint property {property:?}.")));
                }
                if !raw["paint"].is_null() && !raw["paint"].is_object() {
                    return Err(at(i, "paint", "Expected a property object."));
                }
                if !value.is_null() || raw.get("paint").is_some() {
                    let clearing = value.is_null();
                    set(&mut raw["paint"], property, value);
                    if clearing && raw["paint"].as_object().is_some_and(|m| m.is_empty()) {
                        raw.as_object_mut().unwrap().shift_remove("paint");
                    }
                }
            }
            Self::Filter { filter, .. } => set(raw, "filter", filter),
            Self::ZoomRange { min, max, .. } => {
                for (name, bound) in [("minzoom", min), ("maxzoom", max)] {
                    if bound.is_some_and(|z| !(0.0..=24.0).contains(&z)) {
                        return Err(vec![error(
                            DiagnosticCode::ZoomRange,
                            format!("layers[{i}].{name}"),
                            "Expected a zoom from 0 to 24.",
                        )]
                        .into());
                    }
                    set(raw, name, J::from(bound));
                }
            }
        }
        Ok(())
    }
}
