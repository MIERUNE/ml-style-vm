use super::*;
use crate::{GlobalState, Value, analysis::LayerGlobalStateKeys};

impl LayerEditor {
    /// Literal defaults in the current revision. A declared null remains in the map.
    pub fn state_defaults(&self) -> &GlobalState {
        self.compiler.global_state()
    }

    /// Add or replace one declared default, including an explicit null.
    pub fn set_state_default(&mut self, key: &str, value: impl Into<J>) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::set_state_default(key, value)])
    }

    /// Delete a declaration. The host still owns runtime overrides.
    pub fn remove_state_declaration(&mut self, key: &str) -> Result<LayerChanges, Errors<Diagnostic>> {
        self.apply_edits([LayerEdit::remove_state_declaration(key)])
    }

    // Store only readers and incomplete layers. Unknown dependencies require a
    // conservative refresh of all three sections.
    pub(super) fn reader(layer: &Layer) -> Option<Option<LayerGlobalStateKeys>> {
        let keys = layer.global_state_keys();
        keys.as_ref().is_none_or(|keys| !keys.is_empty()).then_some(keys)
    }

    pub(super) fn stage_defaults(
        &self,
        defaults: BTreeMap<&str, Option<J>>,
        batch: &mut EditBatch,
    ) -> Result<(), Errors<Diagnostic>> {
        let mut state = self.state_defaults().clone();
        let changes = &mut batch.changes;
        for (key, raw) in defaults {
            let old = state.values().get(key);
            if let Some(raw) = raw {
                if crate::check_depth(&raw, 2).is_err() {
                    return Err(vec![error(
                        DiagnosticCode::Structure,
                        format!("state[{key:?}].default"),
                        "State default exceeds the JSON nesting limit.",
                    )]
                    .into());
                }
                if let Err(problem) = crate::parse::check_literal(&raw) {
                    return Err(vec![error(
                        DiagnosticCode::Structure,
                        format!("state[{key:?}].default{}", problem.path),
                        problem.message,
                    )]
                    .into());
                }
                let value = Value::from_json(&raw);
                if old.is_some_and(|old| old.structural_eq(&value)) {
                    continue;
                }
                state = state.with_value(key, value);
            } else if old.is_some() {
                state = state.without_key(key);
            } else {
                continue;
            }
            changes.changed_defaults.push(key.into());
        }
        if changes.changed_defaults.is_empty() {
            return Ok(());
        }
        batch.compiler = Some(LayerCompiler::with_defaults(state));

        for (&i, keys) in &self.readers {
            if changes.removed.binary_search(&i).is_ok() {
                continue;
            }
            let reads = |set: &BTreeSet<String>| changes.changed_defaults.iter().any(|key| set.contains(key));
            let (filter, layout, paint) = match keys {
                Some(keys) => (reads(&keys.filter), reads(&keys.layout) || reads(&keys.visibility), reads(&keys.paint)),
                None => (true, true, true),
            };
            if !filter && !layout && !paint {
                continue;
            }
            let staged = match batch.layers.entry(i) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => entry.insert(StagedLayer {
                    raw: self.definitions[i].decode(i)?,
                    edit: Some((self.definitions[i].clone(), Touched::default())),
                }),
            };
            let (_, mark) = staged.edit.as_mut().unwrap();
            mark.rebind_filter = filter;
            mark.rebind_layout = layout;
            mark.rebind_paint = paint;
            changes.edited.push(i);
            if filter {
                changes.filter_edited.push(i);
            }
            if layout {
                changes.layout_edited.push(i);
            }
            if paint {
                changes.paint_edited.push(i);
            }
        }
        for indices in
            [&mut changes.edited, &mut changes.filter_edited, &mut changes.layout_edited, &mut changes.paint_edited]
        {
            indices.sort_unstable();
            indices.dedup();
        }
        Ok(())
    }
}
