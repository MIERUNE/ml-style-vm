use super::*;
use crate::{GlobalState, Value, analysis::LayerGlobalStateKeys};

// Default changes scan just the readers, including incomplete layers (unknown keys).
// Layer edits locate a reader directly. No slots are allocated until the first reader.
#[derive(Clone, Default)]
pub(super) struct Readers {
    entries: Vec<(usize, Option<LayerGlobalStateKeys>)>,
    // Layer index to entry position. Missing slots and usize::MAX both mean no reader.
    slots: Vec<usize>,
}

impl Readers {
    pub(super) fn update(&mut self, i: usize, layer: &Layer) {
        let keys = layer.global_state_keys();
        let slot = self.slots.get(i).copied().unwrap_or(usize::MAX);
        if keys.as_ref().is_some_and(LayerGlobalStateKeys::is_empty) {
            if slot != usize::MAX {
                // stage_defaults sorts and deduplicates the public change lists.
                self.entries.swap_remove(slot);
                self.slots[i] = usize::MAX;
                if let Some(&(moved, _)) = self.entries.get(slot) {
                    self.slots[moved] = slot;
                }
            }
        } else if slot == usize::MAX {
            if i >= self.slots.len() {
                self.slots.resize(i + 1, usize::MAX);
            }
            self.slots[i] = self.entries.len();
            self.entries.push((i, keys));
        } else {
            self.entries[slot].1 = keys;
        }
    }

    pub(super) fn reorder(&mut self, destination: &[usize], len: usize) {
        self.entries.retain_mut(|(i, _)| {
            *i = destination[*i];
            *i < len
        });
        self.slots.clear();
        for (slot, &(i, _)) in self.entries.iter().enumerate() {
            if i >= self.slots.len() {
                self.slots.resize(i + 1, usize::MAX);
            }
            self.slots[i] = slot;
        }
    }

    #[cfg(test)]
    pub(super) fn assert_matches(&self, layers: &[Layer]) {
        let mut count = 0;
        assert!(self.slots.len() <= layers.len());
        for (i, layer) in layers.iter().enumerate() {
            let keys = layer.global_state_keys();
            let slot = self.slots.get(i).copied().unwrap_or(usize::MAX);
            if keys.as_ref().is_some_and(LayerGlobalStateKeys::is_empty) {
                assert_eq!(slot, usize::MAX);
            } else {
                assert_eq!(self.entries[slot], (i, keys));
                count += 1;
            }
        }
        assert_eq!(self.entries.len(), count);
    }
}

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

        // Defaults are staged in key order. Stop at the first changed key
        // without building a separate set of reads for every property.
        let unchanged = |key: &str| changes.changed_defaults.binary_search_by(|name| name.as_str().cmp(key)).is_err();
        for &(i, ref keys) in &self.readers.entries {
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
                // Inspect only the paint readers affected by this batch. Newly
                // introduced reads are already covered by direct declaration edits.
                for (name, value) in self.layers[i].paint_properties().named_values() {
                    if keys.is_none()
                        || value.as_expression().is_some_and(|expr| !expr.all_global_state_keys(unchanged))
                    {
                        changes.paint_properties.push((i, name.into()));
                    }
                }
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
