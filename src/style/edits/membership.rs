use super::*;

// Keep original positions until validation succeeds. The order sentinel is
// at n. Temporary handles above it never alias a removed name.
pub(super) struct Membership<'a> {
    editor: &'a LayerEditor,
    names: HashMap<String, Option<usize>>,
    order: Option<order::Order>,
}

#[cold]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn invalid(message: String) -> Errors<Diagnostic> {
    vec![error(DiagnosticCode::Structure, "layers", message)].into()
}

impl<'a> Membership<'a> {
    pub(super) fn new(editor: &'a LayerEditor) -> Self {
        Self { editor, names: HashMap::default(), order: None }
    }

    fn current(&self, id: &str) -> Option<usize> {
        self.names.get(id).copied().unwrap_or_else(|| self.editor.layer_index(id))
    }

    pub(super) fn lookup(&self, id: &str) -> Result<usize, Errors<Diagnostic>> {
        self.current(id).ok_or_else(|| invalid(format!("Unknown layer {id:?}.")))
    }

    fn order(&mut self) -> &mut order::Order {
        self.order.get_or_insert_with(|| order::Order::new(self.editor.layers.len()))
    }

    fn anchor(&self, before: Option<&str>) -> Result<usize, Errors<Diagnostic>> {
        match before {
            None => Ok(self.editor.layers.len()),
            Some(id) => self.current(id).ok_or_else(|| invalid(format!("Unknown anchor layer {id:?}."))),
        }
    }

    pub(super) fn add(
        &mut self,
        raw: J,
        before: Option<&str>,
        pending: &mut BTreeMap<usize, PendingEdit>,
    ) -> Result<(), Errors<Diagnostic>> {
        let anchor = self.anchor(before)?;
        let id = raw["id"].as_str().ok_or_else(|| invalid("Expected a layer ID.".into()))?;
        if self.current(id).is_some() {
            return Err(
                vec![error(DiagnosticCode::DuplicateLayer, "layers", format!("Duplicate layer ID {id:?}."))].into()
            );
        }
        if raw.get("ref").is_some() {
            return Err(vec![error(
                DiagnosticCode::InvalidReference,
                "layers",
                "Inserting ref layers requires full compilation.",
            )]
            .into());
        }
        if !raw["type"].is_string() {
            return Err(invalid("Expected a string layer type.".into()));
        }
        let slot = self.order().insert_before(anchor);
        self.names.insert(id.into(), Some(slot));
        pending.insert(slot, PendingEdit { original: J::Null, raw, touched: Touched::default() });
        Ok(())
    }

    pub(super) fn remove(&mut self, id: &str) -> Result<usize, Errors<Diagnostic>> {
        let slot = self.lookup(id)?;
        self.order().unlink(slot);
        self.names.insert(id.into(), None);
        Ok(slot)
    }

    pub(super) fn move_layer(&mut self, slot: usize, before: Option<&str>) -> Result<(), Errors<Diagnostic>> {
        let anchor = self.anchor(before)?;
        self.order().move_before(slot, anchor);
        Ok(())
    }

    pub(super) fn add_source(
        &self,
        batch: &mut EditBatch,
        id: &str,
        metadata: SourceMetadata,
    ) -> Result<(), Errors<Diagnostic>> {
        let (ty, line_metrics) = match metadata {
            SourceMetadata::Vector => ("vector", false),
            SourceMetadata::Raster => ("raster", false),
            SourceMetadata::RasterDem => ("raster-dem", false),
            SourceMetadata::Image => ("image", false),
            SourceMetadata::GeoJson { line_metrics } => ("geojson", line_metrics),
        };
        let sources = batch.sources.get_or_insert_with(|| (*self.editor.sources).clone());
        if sources.contains_key(id) {
            return Err(
                vec![error(DiagnosticCode::SourceType, format!("sources[{id:?}]"), "Source already exists.")].into()
            );
        }
        batch.touched_sources.insert(id.into());
        sources.insert(id.into(), serde_json::json!({"type":ty,"lineMetrics":line_metrics}));
        Ok(())
    }

    pub(super) fn remove_source(&self, batch: &mut EditBatch, id: &str) -> Result<(), Errors<Diagnostic>> {
        let sources = batch.sources.get_or_insert_with(|| (*self.editor.sources).clone());
        if sources.remove(id).is_none() {
            return Err(vec![error(
                DiagnosticCode::SourceType,
                format!("sources[{id:?}]"),
                "Expected an existing source.",
            )]
            .into());
        }
        batch.touched_sources.insert(id.into());
        Ok(())
    }

    pub(super) fn stage(
        self,
        batch: &mut EditBatch,
        pending: &mut BTreeMap<usize, PendingEdit>,
    ) -> Result<(), Errors<Diagnostic>> {
        let n = self.editor.layers.len();
        if let Some(order) = self.order {
            let (mut indices, removed) = order.finish();
            for (index, slot) in indices.iter_mut().enumerate() {
                if *slot < n {
                    continue;
                }
                let edit = pending.remove(slot).expect("live insertion");
                let def = Definition::new(index, &edit.raw, None)?;
                batch.regroup.insert(def.fingerprint);
                *slot = n + batch.changes.inserted.len();
                batch.changes.inserted.push(index);
                batch.layers.insert(*slot, StagedLayer { raw: edit.raw, edit: Some((def, edit.touched)) });
            }
            batch.changes.previous_indices = indices;
            batch.changes.removed = removed;
        }
        if let Some(next) = &batch.sources {
            for id in &batch.touched_sources {
                if self.editor.sources.contains_key(id) {
                    batch.changes.removed_sources.push(id.clone());
                }
                if next.contains_key(id) {
                    batch.changes.added_sources.push(id.clone());
                }
            }
            for (i, layer) in self.editor.layers.iter().enumerate() {
                if batch.changes.removed.binary_search(&i).is_ok() {
                    continue;
                }
                if let Some(id) = layer.source()
                    && self.editor.sources.get(id) != next.get(id)
                {
                    return Err(vec![error(
                        DiagnosticCode::SourceType,
                        format!("layers[{i}].source"),
                        format!("Source {id:?} still has a layer."),
                    )]
                    .into());
                }
            }
        }
        Ok(())
    }
}
