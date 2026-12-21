//! Atomic edits to a fixed set of style layers.
use super::{
    CompiledLayers, Diagnostic, DiagnosticCode, Layer, LayerCompiler, Severity, StyleCompiler,
    compatibility::LayerInput, compiler::LayoutGroups, incremental::Reuse, programs::Programs, validation,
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
    /// Set a paint property immediately, without a transition.
    Paint {
        /// ID of the layer to edit.
        id: &'a str,
        /// Paint property name, such as `line-color`.
        property: &'a str,
        /// Literal, expression or legacy function. JSON null removes the declaration.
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

/// Indices into [`LayerEditor::layers`] in original drawing order, without duplicates.
#[derive(Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerChanges {
    /// Declarations that changed and were recompiled.
    pub edited: Vec<usize>,
    /// Subset of `edited` whose only changes were paint declarations. Their filter
    /// programs are unchanged, but they may now require different feature data.
    pub paint_only: Vec<usize>,
    /// The edited layers and peers in their old or new layout groups. Refresh group-dependent
    /// caches for these indices. A hash collision may include additional peers.
    pub affected: Vec<usize>,
}

struct Context {
    ids: HashMap<String, usize>,
    compiler: LayerCompiler<'static>,
}

#[derive(Clone)]
struct Definition {
    json: Arc<str>,
    // Keep explicit paint separate so layout edits and group peers never decode it.
    paint: Option<Arc<str>>,
    fingerprint: u64,
}

fn error(code: DiagnosticCode, path: impl Into<String>, message: impl Into<String>) -> Diagnostic {
    Diagnostic { severity: Severity::Error, code, path: path.into(), message: message.into() }
}

fn at(i: usize, field: &str, message: impl Into<String>) -> Errors<Diagnostic> {
    vec![error(DiagnosticCode::Structure, format!("layers[{i}].{field}"), message)].into()
}

#[derive(Default)]
pub(super) struct Touched {
    pub(super) filter: bool,
    pub(super) layout: BTreeSet<String>,
    pub(super) paint: BTreeSet<String>,
}

const STORED_FIELDS: [&str; 8] = ["id", "type", "source", "source-layer", "filter", "layout", "minzoom", "maxzoom"];

impl Definition {
    fn new(i: usize, raw: &J) -> Result<Self, Errors<Diagnostic>> {
        // Bound the whole declaration before recursive serialization, including extensions.
        if crate::check_depth(raw, 1).is_err() {
            return Err(at(i, "id", "Layer exceeds the JSON nesting limit."));
        }
        let fingerprint = LayoutGroups::fingerprint(LayerInput::new(raw, None));
        // Removing and restoring a property can reorder declarations. Only the
        // outer keys are unordered. Nested object order is observable in expressions.
        let paint = match &raw["paint"] {
            J::Null => None,
            J::Object(map) if map.is_empty() => None,
            J::Object(map) => Some(serde_json::to_string(&map.iter().collect::<BTreeMap<_, _>>()).unwrap().into()),
            malformed => Some(malformed.to_string().into()),
        };
        let mut compact = serde_json::Map::new();
        if let Some(fields) = raw.as_object() {
            for key in STORED_FIELDS {
                if let Some(value) = fields.get(key) {
                    compact.insert(key.into(), value.clone());
                }
            }
        }
        Ok(Self { json: J::Object(compact).to_string().into(), paint, fingerprint })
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
///     LayerEdit::Paint { id: "roads", property: "line-width", value: json!(3) },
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

    /// Apply operations in input order, validating and compiling each final declaration once.
    /// Later writes to the same field win. Invalid targets, properties or zoom bounds, or
    /// errors compiling the final paint, layout or filter, leave the entire revision unchanged.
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
                    if mark.paint.is_empty()
                        && let Some(paint) = &self.definitions[i].paint
                    {
                        raw["paint"] = paint.parse().map_err(|e: serde_json::Error| at(i, "paint", e.to_string()))?;
                    }
                    mark.paint.insert((*property).into());
                }
                LayerEdit::ZoomRange { .. } => {}
            }
            edit.apply(i, &self.layers[i], raw)?;
        }

        let mut updates = BTreeMap::new();
        let mut paint_only = Vec::new();
        for (&i, raw) in &pending {
            let old = &self.definitions[i];
            let mut def = Definition::new(i, raw)?;
            if touched[&i].paint.is_empty() {
                def.paint = old.paint.clone();
            }
            if def.json == old.json {
                if def.paint == old.paint {
                    continue;
                }
                paint_only.push(i);
            }
            updates.insert(i, def);
        }
        if updates.is_empty() {
            return Ok(LayerChanges::default());
        }
        pending.retain(|i, _| updates.contains_key(i));
        // Resolve every split and merge against the final batch, in global layer order.
        // Visit each old/new bucket once, even when many edits share a layout.
        let regroup = paint_only.len() != updates.len();
        let mut affected = Vec::new();
        let mut visited = crate::hash::HashSet::default();
        for (&i, def) in &updates {
            for key in [self.definitions[i].fingerprint, def.fingerprint] {
                if visited.insert(key)
                    && let Some(peers) = self.members.get(&key)
                {
                    affected.extend_from_slice(peers);
                }
            }
        }

        // Each layer belongs to one bucket. Paint alone cannot split or merge
        // groups, so report the peers without decoding their declarations.
        affected.sort_unstable();
        if regroup {
            for &j in &affected {
                if let Entry::Vacant(entry) = pending.entry(j) {
                    entry.insert(self.definitions[j].decode(j)?);
                }
            }
        } else {
            visited.clear();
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
                    mark,
                    self.uncompiled[i],
                    &mut programs,
                    &mut |path, msg| {
                        let reported = (mark.filter && path.starts_with("filter"))
                            || mark.paint.iter().any(|k| path.starts_with(&format!("paint[{k:?}]")))
                            || mark.layout.iter().any(|k| path.starts_with(&format!("layout[{k:?}]")));
                        if reported {
                            errors.push(error(DiagnosticCode::Compilation, format!("layers[{i}].{path}"), msg));
                        }
                    },
                );
                validation::check_edit(i, raw, &layer, mark, &mut errors);
                next_uncompiled.push((i, bits));
                layer
            } else {
                old.clone()
            };
            if regroup {
                groups.assign(i, LayerInput::new(raw, None), &mut layer);
            }
            next.push((i, layer));
        }
        if !errors.is_empty() {
            return Err(errors.into());
        }
        drop(programs);
        let changes = LayerChanges { edited: updates.keys().copied().collect(), paint_only, affected };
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
        let layout = matches!(self, Self::Layout { .. });
        match self {
            Self::Layout { property, value, .. } | Self::Paint { property, value, .. } => {
                let (section, known) = if layout {
                    ("layout", layer.layout_properties().get(property).is_some())
                } else {
                    ("paint", layer.paint_properties().get(property).is_some())
                };
                if !known {
                    return Err(at(i, section, format!("Unknown {section} property {property:?}.")));
                }
                if !raw[section].is_null() && !raw[section].is_object() {
                    return Err(at(i, section, "Expected a property object."));
                }
                if !value.is_null() || raw.get(section).is_some() {
                    let clearing = value.is_null();
                    set(&mut raw[section], property, value);
                    if clearing && raw[section].as_object().is_some_and(|m| m.is_empty()) {
                        raw.as_object_mut().unwrap().shift_remove(section);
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
