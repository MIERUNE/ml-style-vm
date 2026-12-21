//! Reuse matching layer indices and optional line paint rows in feature order. Look up local
//! dictionary IDs first, then consult the scan's cache by attribute value.
use super::*;
use core::ops::Range;

pub(super) const SAMPLE: usize = 32;
const MAX_GROUPS: usize = 256;
const MAX_VALUES: usize = 2048;
const MAX_KEYS: usize = 15;

pub(super) struct GroupKeys(Vec<String>);

impl GroupKeys {
    pub(super) fn collect(
        layers: usize,
        keys: &[Property],
        filters: &[Arc<crate::Expression>],
        properties: &PropertyPlan,
    ) -> Option<Self> {
        use Paint::*;
        // Limit storage to fixed-size scalar outputs and avoid the grouping
        // overhead on small plans.
        if layers < 8
            || filters.is_empty()
            || keys.len() > 6
            || !keys.iter().all(|key| {
                matches!(
                    key,
                    Property::Paint(LineWidth | LineColor | LineOpacity | LineBlur | LineOffset | LineGapWidth)
                )
            })
        {
            return None;
        }
        let allowed = D::FEATURE_PROPERTIES | D::GEOMETRY_TYPE | D::ZOOM | D::GLOBAL_STATE;
        let mut names = alloc::collections::BTreeSet::new();
        let expressions = filters.iter().chain(properties.programs.iter().map(|p| &p.expr));
        let direct = properties.direct.iter().filter(|p| p.as_literal().is_none());
        for (deps, keys) in expressions
            .map(|e| (e.dependencies(), e.property_keys()))
            .chain(direct.map(|p| (p.dependencies(), p.property_keys())))
        {
            let PropertyKeys::Known(keys) = keys else { return None };
            if !allowed.contains(deps) {
                return None;
            }
            names.extend(keys);
            if names.len() > MAX_KEYS {
                return None;
            }
        }
        Some(Self(names.into_iter().collect()))
    }
}

pub(super) enum Input<'a> {
    Full(&'a Feature),
    Parts(&'a Properties, crate::GeometryType),
}

impl<'a> Input<'a> {
    fn parts(&self) -> (&'a Properties, Option<crate::GeometryType>) {
        match self {
            Self::Full(f) => (&f.properties, f.geometry_type),
            Self::Parts(p, ty) => (p, Some(*ty)),
        }
    }
}

impl LayerScan<'_> {
    // Return the processed prefix. The caller sends the untouched suffix to
    // the normal bulk evaluator on a dictionary change or a cache limit.
    pub(super) fn grouped_prefix<'a>(
        &mut self,
        ctx: &mut EvalContext<'a>,
        features: &'a [Feature],
        visit: &mut impl FnMut(usize, usize, &[Value]),
    ) -> usize {
        self.grouped_inputs(ctx, features.len(), |i| Input::Full(&features[i]), visit)
    }

    // Probe both row caches using borrowed tags. Only a miss needs a Feature.
    pub(super) fn grouped_inputs<'a>(
        &mut self,
        ctx: &mut EvalContext<'a>,
        len: usize,
        at: impl Fn(usize) -> Input<'a>,
        visit: &mut impl FnMut(usize, usize, &[Value]),
    ) -> usize {
        let Some(names) = &self.plan.group_keys else {
            return 0;
        };
        if len < SAMPLE || !ctx.environment.globals.zoom.is_finite() || !self.filter_zoom.is_finite() {
            return 0;
        }
        let Properties::Tags(first) = at(0).parts().0 else {
            return 0;
        };
        let table = first.table();
        if table.keys.len() > 1024 || table.values.len() > u16::MAX as usize {
            return 0;
        }
        let mut slots = Vec::new();
        let keys = names.0.iter().enumerate().map(|(i, k)| (k.as_str(), Some(i)));
        if !table.bind_indexed(&mut slots, None, keys, names.0.len()) {
            slots.extend(table.keys.iter().map(|k| names.0.iter().position(|name| name == &**k)));
        }
        let mut cache = HashMap::<[u16; MAX_KEYS + 1], Range<usize>>::default();
        let mut layers = Vec::new();
        let mut values = Vec::new();
        let width = self.plan.keys.len();
        // Filter-only plans still store one layer index per matching row.
        let max_rows = MAX_VALUES / width.max(1);
        let mut tile_key = Vec::new();
        self.tiles.prepare(ctx.environment.globals.zoom, self.filter_zoom);
        let mut sample = if len >= 16 * SAMPLE { 2 * SAMPLE } else { SAMPLE };
        for i in 0..len {
            if cache.len() == MAX_GROUPS {
                return i;
            }
            if i == sample && cache.len() > sample * 3 / 4 {
                // A cycle nearly as long as the sample has only just begun to
                // repeat. Allow one more block on long runs with some hits.
                if sample != 2 * SAMPLE || cache.len() == sample {
                    return i;
                }
                sample *= 2;
            }
            let input = at(i);
            let (properties, ty) = input.parts();
            let Properties::Tags(tags) = properties else {
                return i;
            };
            if !Arc::ptr_eq(tags.table(), table) {
                return i;
            }
            let mut key = [0u16; MAX_KEYS + 1];
            key[MAX_KEYS] = ty.map_or(0, |t| t as u16 + 1);
            // Zero means absent. As in Properties::get the last valid tag wins.
            for (k, v) in tags.pairs() {
                if let Some(&Some(slot)) = slots.get(k as usize)
                    && (v as usize) < table.values.len()
                {
                    key[slot] = v as u16 + 1;
                }
            }
            if let Some(range) = cache.get(&key) {
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|p| p.grouped_hits += 1);
                for row in range.clone() {
                    visit(i, layers[row], &values[row * width..(row + 1) * width]);
                }
                continue;
            }
            let start = layers.len();
            let reusable = self.tiles.key(&mut tile_key, key[MAX_KEYS], &key[..names.0.len()], table);
            if reusable && let Some(hit) = self.tiles.get(&tile_key) {
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|p| p.tile_hits += 1);
                for (j, &layer) in hit.layers.iter().enumerate() {
                    visit(i, layer, &hit.values[j * width..(j + 1) * width]);
                }
                if layers.len() + hit.layers.len() >= max_rows {
                    return i + 1;
                }
                layers.extend_from_slice(&hit.layers);
                values.extend_from_slice(&hit.values);
            } else {
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|p| p.grouped_misses += 1);
                let (feature, local);
                let current = match input {
                    Input::Full(f) => {
                        ctx.set_feature(f);
                        &*ctx
                    }
                    Input::Parts(p, ty) => {
                        #[cfg(feature = "internal-filter-profile")]
                        crate::filter_profile::update(|p| p.owned_features += 1);
                        feature = Feature::new(p.clone()).with_geometry_type(ty);
                        local = EvalContext { feature: Some(&feature), ..ctx.clone() };
                        &local
                    }
                };
                self.evaluate_context(current, |layer, row| {
                    visit(i, layer, row);
                    if layers.len() < max_rows {
                        layers.push(layer);
                        values.extend_from_slice(row);
                    }
                });
                if layers.len() >= max_rows {
                    return i + 1;
                }
                if reusable {
                    self.tiles.insert(&tile_key, &layers[start..], &values[start * width..]);
                }
            }
            cache.insert(key, start..layers.len());
        }
        len
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{GeometryType, style::Style};
    use alloc::vec;
    use serde_json::json;

    fn plan(width: serde_json::Value) -> LayerPlan {
        let layers: Vec<_> = (0..8)
            .map(|i| {
                json!({
                    "id": alloc::format!("line-{i}"), "type":"line", "source":"s",
                    "filter":["all",["==",["geometry-type"],"LineString"],["<",["zoom"],11]],
                    "paint":{"line-width":width,"line-offset":i}
                })
            })
            .collect();
        let doc = Style::parse_lenient(json!({"layers": layers}));
        LayerPlan::new(doc.layers(), [Paint::LineWidth, Paint::LineOffset]).unwrap()
    }

    fn features(n: u32, base: f64) -> Vec<Feature> {
        let table = Arc::new(TagTable::new(
            vec!["w".into(), "w".into()],
            (0..n).map(|i| Value::Number(base + i as f64)).collect(),
            (0..n).flat_map(|i| [0, 0, 1, i, 1, u32::MAX]).collect(),
        ));
        (0..n)
            .map(|i| {
                Feature::new(Properties::tags(table.clone(), 6 * i..6 * i + 6))
                    .with_geometry_type(GeometryType::LineString)
            })
            .collect()
    }

    fn check(batch: &[Feature], prefix: usize) {
        let plan = plan(json!(["number", ["get", "w"], 1]));
        let mut scan = plan.scan(&Environment::at_zoom(12.).with_filter_zoom(10.));

        assert_eq!(scan.grouped_prefix(&mut EvalContext::at_zoom(12.), batch, &mut |_, _, _| {}), prefix);
        let bits = |row: &[Value]| [0, 1].map(|i| row[i].as_f64().unwrap().to_bits());
        let mut expected = Vec::new();
        for (i, f) in batch.iter().enumerate() {
            scan.evaluate(f, |layer, row| expected.push((i, layer, bits(row)))).unwrap();
        }
        assert!(!expected.is_empty());
        let mut actual = Vec::new();
        scan.evaluate_many(batch, |i, layer, row| actual.push((i, layer, bits(row)))).unwrap();
        assert_eq!(expected, actual);
    }

    #[test]
    fn dictionary_change_and_geometry_preserve_row_order() {
        let mut inputs = features(3, 2.);
        inputs.push(inputs[0].clone().with_geometry_type(GeometryType::Point));
        let mut batch: Vec<_> = inputs.into_iter().cycle().take(64).collect();
        batch.extend(features(3, 20.));
        check(&batch, 64);
    }

    #[test]
    fn long_batches_distinguish_a_cycle_from_distinct_rows() {
        for period in [30, 60] {
            let batch: Vec<_> = features(period, 1.).into_iter().cycle().take(512).collect();
            check(&batch, batch.len());
        }
        check(&features(512, 1.), 2 * SAMPLE);
        let mut sparse = features(512, 1.);
        sparse[1] = sparse[0].clone();
        check(&sparse, 4 * SAMPLE);
    }

    #[test]
    fn resume_after_sparse_sample_or_full_value_buffer() {
        let mut inputs = features(300, 1.);
        check(&inputs, SAMPLE);
        inputs.splice(0..0, vec![inputs[0].clone(); SAMPLE]);
        check(&inputs, SAMPLE + MAX_VALUES / (8 * 2));
    }

    #[test]
    fn across_tiles_use_values_and_both_zooms() {
        let plan = plan(json!(["step", ["zoom"], ["number", ["get", "w"], 1], 13, 99]));
        for budget in [0, 1, 256 * 1024] {
            let mut scan = plan.scan(&Environment::at_zoom(12.)).with_cache_budget(budget);
            for (base, display, tile, expected) in [
                (2., 12., 10., Some(2.)),
                (7., 12., 10., Some(7.)),
                (2., 12., 10., Some(2.)),
                (2., 13., 10., Some(99.)),
                (2., 13., 11., None),
                (2., 13., 10., Some(99.)),
            ] {
                if scan.environment.globals.zoom != display || scan.filter_zoom != tile {
                    scan = plan.scan(&Environment::at_zoom(display).with_filter_zoom(tile)).with_cache_budget(budget);
                }
                let batch = vec![features(1, base).pop().unwrap(); SAMPLE];
                let mut count = 0;
                scan.evaluate_many(&batch, |i, layer, row| {
                    assert_eq!((i, layer), (count / 8, count % 8));
                    assert_eq!(row[0].as_f64(), expected);
                    count += 1;
                })
                .unwrap();
                assert_eq!(count, if expected.is_some() { SAMPLE * 8 } else { 0 });
            }
        }
    }

    #[test]
    fn filter_only_rows_replay_across_tables_and_resume_at_capacity() {
        let layers: Vec<_> = (0..65)
            .map(|i| {
                json!({
                    "id": alloc::format!("line-{i}"),"type":"line","source":"s",
                    "filter":["has","w"]
                })
            })
            .collect();
        let doc = Style::parse_lenient(json!({"layers":layers}));
        let plan = LayerPlan::filters_only(doc.layers());
        assert_eq!(plan.layer_count(), 65);
        for budget in [0, 256 * 1024] {
            let mut scan = plan.scan(&Environment::at_zoom(12.)).with_cache_budget(budget);
            for _ in 0..2 {
                let fs = features(64, 1.);
                let mut count = 0;
                let prefix = scan.grouped_prefix(&mut EvalContext::at_zoom(12.), &fs, &mut |_, _, _| count += 1);
                assert_eq!(prefix, MAX_VALUES.div_ceil(65));
                assert_eq!(count, prefix * 65);
                let mut rows = 0;
                scan.evaluate_many(&fs, |i, layer, values| {
                    assert!(values.is_empty());
                    assert_eq!((i, layer), (rows / 65, rows % 65));
                    rows += 1;
                })
                .unwrap();
                assert_eq!(rows, fs.len() * 65);
            }
        }
    }

    #[test]
    fn other_inputs_disable_grouping() {
        for width in [json!(["number", ["id"], 1]), json!(["number", ["get", ["string", ["get", "key"]]], 1])] {
            assert!(plan(width).group_keys.is_none());
        }
    }
}
