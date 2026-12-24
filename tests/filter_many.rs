use ml_style_vm::GeometryType;
use ml_style_vm::{EvalContext, Expression, Feature, Properties, TagTable, Value, compile_filter, plan::FilterPlan};
use serde_json::{Value as Json, json};
use std::sync::Arc;

fn filters<const N: usize>(inputs: [Json; N]) -> [Arc<Expression>; N] {
    inputs.map(|input| Arc::new(compile_filter(&input, None).unwrap()))
}

fn features(values: Vec<Value>, n: usize) -> Vec<Feature> {
    let keys: Vec<_> = vec!["kind".into(), "kind".into(), "unused".into()];
    let mut indices = Vec::new();
    let mut ranges = Vec::new();
    for i in 0..n {
        let start = indices.len() as u32;
        let value = (i % values.len()) as u32;
        // Duplicate key names, unrelated properties, invalid indices and
        // an incomplete pair. The second valid tag for "kind" wins.
        indices.extend([0, 0, 2, 0, 1, value, 1, u32::MAX, u32::MAX, 0, 1]);
        ranges.push((start, indices.len() as u32));
    }
    let table = Arc::new(TagTable::new(keys, values, indices));
    ranges
        .into_iter()
        .enumerate()
        .map(|(i, (start, end))| {
            let mut input = Feature::new(Properties::tags(table.clone(), start..end));
            input.geometry_type = Some(if i % 3 == 0 { GeometryType::Point } else { GeometryType::LineString });
            input.id = Some(Value::Number(i as f64));
            input
        })
        .collect()
}

// Saved work is visible only with internal-testing. Other builds check the public results.
fn evaluate_many(plan: &FilterPlan, ctx: &EvalContext, batch: &[Feature], out: &mut [bool]) -> Option<usize> {
    #[cfg(feature = "internal-testing")]
    {
        let mut public = out.to_vec();
        plan.evaluate_many(ctx, batch, &mut public).unwrap();
        let copied = plan.evaluate_many_counted(ctx, batch, out).unwrap();
        assert_eq!(public, out);
        Some(copied)
    }
    #[cfg(not(feature = "internal-testing"))]
    {
        plan.evaluate_many(ctx, batch, out).unwrap();
        None
    }
}

#[track_caller]
fn assert_copied(copied: Option<usize>, expected: usize) {
    if let Some(copied) = copied {
        assert_eq!(copied, expected);
    }
}

fn check(plan: &FilterPlan, expressions: &[Arc<Expression>], batch: &[Feature], z: f64) -> Option<usize> {
    let mut ctx = EvalContext::default();
    ctx.set_zoom(z);
    let mut out = vec![true; batch.len() * expressions.len()];
    let reused = evaluate_many(plan, &ctx, batch, &mut out);
    assert!(ctx.feature().is_none());
    for (row, feature) in out.chunks_exact(expressions.len()).zip(batch) {
        ctx.set_feature(feature);
        for (actual, expr) in row.iter().zip(expressions) {
            assert_eq!(*actual, matches!(expr.evaluate(&ctx), Value::Bool(true)));
        }
    }
    reused
}

#[test]
fn truthy_filters_share_a_dictionary_with_other_string_tests() {
    let filters = filters([
        json!(["==", ["get", "kind"], "road"]),
        json!(["to-boolean", ["get", "kind"]]),
        json!(["!", ["to-boolean", ["get", "kind"]]]),
    ]);
    let plan = FilterPlan::new(&filters);
    let values = vec![Value::from("road"), Value::from(""), Value::from("other"), Value::Number(0.), Value::Null];
    let batch = features(values, 200);
    assert!(check(&plan, &filters, &batch, 0.).is_none_or(|n| n > 0));
}

#[test]
fn rows_are_local_to_the_call_and_dictionary() {
    let filters = filters([
        json!(["==", ["get", "kind"], "a"]),
        json!(["==", ["geometry-type"], "Point"]),
        json!(["step", ["zoom"], ["has", "kind"], 10, ["==", ["get", "kind"], "b"]]),
    ]);
    let plan = FilterPlan::new(&filters);
    let mut batch = features(vec![Value::from("a"), Value::from("b")], 100);
    batch.push(Feature::default());
    batch.extend(features(vec![Value::from("b"), Value::from("a")], 100));
    for zoom in [9., 12., 9.] {
        assert_copied(check(&plan, &filters, &batch, zoom), 192);
    }
    assert_copied(check(&plan, &filters, &batch[..3], 9.), 0);
}

#[test]
fn distinct_inputs_and_non_property_dependencies_fall_back() {
    let batch = features((0..120).map(|i| Value::Number(i as f64)).collect(), 240);
    let by_tag = filters([json!(["==", ["get", "kind"], 3])]);
    let plan = FilterPlan::new(&by_tag);
    assert_copied(check(&plan, &by_tag, &batch, 0.), 0);

    let by_id = filters([json!(["==", ["id"], 37])]);
    let batch = features(vec![Value::Number(0.)], 120);
    assert_copied(check(&FilterPlan::new(&by_id), &by_id, &batch, 0.), 0);

    let dynamic = filters([json!(["has", ["to-string", ["get", "kind"]]])]);
    assert_copied(check(&FilterPlan::new(&dynamic), &dynamic, &batch, 0.), 0);
}

#[test]
fn batch_size_does_not_limit_the_number_of_results() {
    let filters = filters([json!(["==", ["get", "kind"], 1100]), json!(["==", ["geometry-type"], "Point"])]);
    let mut batch = features((0..1200).map(|i| Value::Number(i as f64)).collect(), 2400);
    // A repetitive start followed by more unique rows than the index retains.
    let first = batch[64].clone();
    batch[..64].fill(first);
    assert!(check(&FilterPlan::new(&filters), &filters, &batch, 0.).is_none_or(|n| n > 0));
}

#[test]
fn missing_and_null_are_distinct_for_has() {
    let filters = filters([json!(["has", "kind"])]);
    let table = Arc::new(TagTable::new(vec!["kind".into()], vec![Value::Null], vec![0, 0]));
    let batch: Vec<_> = (0..80).map(|i| Feature::new(Properties::tags(table.clone(), 0..2 * (i % 2)))).collect();
    let plan = FilterPlan::new(&filters);
    assert_copied(check(&plan, &filters, &batch, 0.), 78);
    assert_copied(evaluate_many(&plan, &EvalContext::default(), &[], &mut []), 0);
    assert_copied(evaluate_many(&FilterPlan::new(&[]), &EvalContext::default(), &batch, &mut []), 0);
}

#[test]
#[should_panic]
fn output_must_contain_whole_rows() {
    let filters = filters([json!(["has", "kind"])]);
    FilterPlan::new(&filters).evaluate_many(&EvalContext::default(), &[Feature::default()], &mut []).unwrap();
}

#[test]
fn packed_tag_keys_preserve_missing_and_last_valid_at_the_word_boundary() {
    let filters = filters(std::array::from_fn::<_, 8, _>(|i| json!(["has", format!("k{i}")])));
    let plan = FilterPlan::new(&filters);
    // Eight fields of eight bits, then nine bits (general path), then an empty dictionary.
    for n in [255, 256, 0] {
        let table = Arc::new(TagTable::new(
            (0..8).map(|i| format!("k{i}").into()).collect(),
            vec![Value::Null; n],
            vec![0, 0, 7, 254, 7, 0, 7, u32::MAX, 7, 254, 0, 0, 7, 0, 7, 255],
        ));
        let batch: Vec<_> = (0..80)
            .map(|i| {
                let (start, end) = [(0, 0), (0, 2), (0, 8), (8, 10), (0, 4), (10, 14), (14, 16)][i % 7];
                Feature::new(Properties::tags(table.clone(), start..end))
            })
            .collect();
        assert_copied(
            check(&plan, &filters, &batch, 0.),
            match n {
                0 => 79,
                256 => 74,
                _ => 75,
            },
        );
    }
}

#[test]
fn small_batches_with_geometry() {
    let filters = filters(std::array::from_fn::<_, 8, _>(|i| {
        json!(["all", ["==", ["geometry-type"], "Point"], ["==", ["get", "kind"], i]])
    }));
    let plan = FilterPlan::new(&filters);
    #[cfg(feature = "internal-testing")]
    assert_eq!(plan.scan(&ml_style_vm::Environment::at_zoom(12.)).dispatch_key(), Some("kind"));
    let mut batch = features(vec![Value::Number(1.), Value::Number(2.)], 16);
    for (i, f) in batch.iter_mut().enumerate() {
        f.geometry_type =
            [None, Some(GeometryType::Point), Some(GeometryType::LineString), Some(GeometryType::Polygon)][i % 4];
    }
    assert_copied(check(&plan, &filters, &batch, 0.), 12);
    // The same dictionary index selects a different group in the next run.
    let mut reversed = features(vec![Value::Number(2.), Value::Number(1.)], 16);
    for (f, original) in reversed.iter_mut().zip(&batch) {
        f.geometry_type = original.geometry_type;
    }
    let joined = [batch.as_slice(), reversed.as_slice()].concat();
    assert_copied(check(&plan, &filters, &joined, 0.), 24);
    batch[10].geometry_type = Some(GeometryType::Unknown);
    assert_copied(check(&plan, &filters, &batch, 0.), 6);
    assert_copied(check(&plan, &filters, &batch[..7], 0.), 0);
}

#[test]
fn image_availability_can_change_between_rows() {
    let [filter] =
        filters([json!(["==", ["to-string", ["coalesce", ["image", "first"], ["image", "fallback"]]], "first"])]);
    let plan = FilterPlan::new(&[filter]);
    let features = features(vec![Value::Number(1.)], 64);
    let available = std::sync::atomic::AtomicBool::new(false);
    let lookup = |name: &str| {
        if name == "first" {
            available
                .store(!available.load(std::sync::atomic::Ordering::Relaxed), std::sync::atomic::Ordering::Relaxed);
            available.load(std::sync::atomic::Ordering::Relaxed)
        } else {
            name == "fallback"
        }
    };
    let ctx = EvalContext::at_zoom(0.).with_image_lookup(&lookup);
    let mut rows = [false; 64];
    plan.evaluate_many(&ctx, &features, &mut rows).unwrap();
    assert_eq!(rows, std::array::from_fn(|i| i % 2 == 0));
}

#[test]
fn stateful_filter_batches_reject_before_writing_any_row() {
    use ml_style_vm::{analysis::Dependencies, plan::ScanError};

    let filters = filters([json!(false), json!(["all", ["has", "absent"], ["==", ["feature-state", "x"], 12]])]);
    let plan = FilterPlan::new(&filters);
    assert!(plan.dependencies().contains(Dependencies::FEATURE_PROPERTIES | Dependencies::FEATURE_STATE));
    let ctx = EvalContext::at_zoom(3.);
    let mut scan = plan.scan(ctx.environment());
    let features = [Feature::default(), Feature::default()];
    let mut out = [true; 4];
    let err = Err(ScanError::FeatureStateRequired);
    assert_eq!(plan.evaluate_many(&ctx, &features, &mut out), err);
    assert_eq!(out, [true; 4]);
    assert_eq!(scan.evaluate_many(&features, &mut out), err);
    assert_eq!(out, [true; 4]);
    assert_eq!(plan.evaluate_many(&ctx, &[], &mut []), err);
    assert_eq!(scan.evaluate_many(&[], &mut []), err);

    #[cfg(feature = "internal-testing")]
    {
        assert_eq!(plan.evaluate_many_counted(&ctx, &features, &mut out), Err(ScanError::FeatureStateRequired));
        assert_eq!(out, [true; 4]);
        assert_eq!(scan.evaluate_many_counted(&features, &mut out), Err(ScanError::FeatureStateRequired));
        assert_eq!(out, [true; 4]);
    }

    #[cfg(feature = "archive")]
    {
        let mut builder = ml_style_vm::archive::ArchiveBuilder::default();
        let id = builder.filter_plan(&plan).unwrap();
        let restored = builder.finish().restore().unwrap();
        let copy = &restored.filter_plans[id as usize];
        assert_eq!(copy.dependencies(), plan.dependencies());
        assert_eq!(copy.evaluate_many(&ctx, &features, &mut out), err);
        assert_eq!(out, [true; 4]);
    }
}

#[test]
fn replacing_features_never_reuses_the_previous_state() {
    let first = Feature::default();
    let second = Feature::default();
    let state = ml_style_vm::Object::from_iter([("x".into(), Value::Number(12.))]);
    let filters = filters([json!(["==", ["feature-state", "x"], 12])]);
    let plan = FilterPlan::new(&filters);
    let mut ctx = EvalContext::at_zoom(8.).with_feature_and_state(&first, &state);
    let mut scan = plan.scan(ctx.environment());
    let mut out = [false];
    scan.evaluate_with_state(&first, &state, &mut out).unwrap();
    assert!(out[0]);
    let err = Err(ml_style_vm::plan::ScanError::FeatureStateRequired);
    assert_eq!(plan.evaluate_many(&ctx, std::slice::from_ref(&second), &mut out), err);
    assert!(out[0]);
    assert!(std::ptr::eq(ctx.feature_state().unwrap(), &state));
    ctx.set_feature(&second);
    assert!(ctx.feature_state().is_none());
    scan.evaluate(&second, &mut out).unwrap();
    assert!(!out[0]);
    ctx.set_feature_and_state(&first, &state);
    scan.evaluate_with_state(&first, &state, &mut out).unwrap();
    assert!(out[0]);
    let mut ctx = ctx.with_feature(&second);
    assert!(ctx.feature_state().is_none());
    assert_eq!(ctx.globals().zoom, 8.);
    ctx.set_feature_state(&state);
    ctx.set_feature(None);
    assert!(ctx.feature().is_none() && ctx.feature_state().is_none());
}

#[test]
fn image_lookups_before_a_rejection_are_observable_by_later_filters() {
    let test = json!(["==", ["to-string", ["coalesce", ["image", "first"], ["image", "fallback"]]], "first"]);
    let expressions = filters([json!(["all", test, false]), test]);
    let plan = FilterPlan::new(&expressions);
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let lookup = |name: &str| {
        if name != "first" {
            return true;
        }
        calls.store(calls.load(std::sync::atomic::Ordering::Relaxed) + 1, std::sync::atomic::Ordering::Relaxed);
        calls.load(std::sync::atomic::Ordering::Relaxed) == 1
    };
    let f = Feature::default();
    let ctx = EvalContext::new(&f).with_image_lookup(&lookup);
    let mut row = [false; 2];
    plan.evaluate(&ctx, &mut row).unwrap();
    assert_eq!(row, [false, false]);
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 2);
}

#[test]
fn chunked_scan_rebinds_dictionaries_and_never_copies_across_calls() {
    let filters = filters([
        json!(["==", ["get", "kind"], "a"]),
        json!(["step", ["zoom"], false, 10, ["==", ["get", "kind"], "b"]]),
    ]);
    let plan = FilterPlan::new(&filters);
    let a = features(vec![Value::from("a"), Value::from("b")], 96);
    let b = features(vec![Value::from("b"), Value::from("a")], 96);
    for zoom in [10., 9., 11.] {
        let mut ctx = EvalContext::at_zoom(zoom);
        let mut scan = plan.scan(ctx.environment());
        for chunk in [&a, &b, &a].into_iter().flat_map(|batch| batch.chunks(40)) {
            let mut rows = vec![false; chunk.len() * plan.filter_count()];
            scan.evaluate_many(chunk, &mut rows).unwrap();
            #[cfg(feature = "internal-testing")]
            assert!(scan.evaluate_many_counted(chunk, &mut rows.clone()).unwrap() <= chunk.len() - 2);
            for (feature, row) in chunk.iter().zip(rows.chunks_exact(plan.filter_count())) {
                ctx.set_feature(feature);
                for (expr, &actual) in filters.iter().zip(row) {
                    assert_eq!(actual, expr.evaluate(&ctx).is_truthy());
                }
            }
        }
    }
}

#[test]
fn packed_dispatch_rebinds_for_reordered_keys_values_and_zoom_changes() {
    let filters = filters(["a", "b", "c", "d"].map(|kind| {
        json!(["all", ["==", ["get", "kind"], kind], ["has", "active"], ["step", ["zoom"], false, 10, true]])
    }));
    let plan = FilterPlan::new(&filters);
    #[cfg(feature = "internal-testing")]
    assert_eq!(plan.scan(&ml_style_vm::Environment::at_zoom(12.)).dispatch_key(), Some("kind"));
    let mut scans = [11., 9., 10.].map(|z| (z, plan.scan(&ml_style_vm::Environment::at_zoom(z))));
    for reversed in [false, true, false] {
        let mut keys = vec!["kind".into(), "active".into()];
        let mut values = vec![Value::from("b"), Value::from("a"), Value::from("unmatched")];
        if reversed {
            keys.reverse();
            values.reverse();
        }
        let k = u32::from(reversed);
        let table = Arc::new(TagTable::new(keys, values, vec![k, 0, 1 - k, 1, k, 1, 1 - k, 1, k, 2, 1 - k, 1]));
        let weak = Arc::downgrade(&table);
        let batch: Vec<_> = (0..80)
            .map(|i| {
                let start = (i % 3) * 4;
                Feature::new(Properties::tags(table.clone(), start..start + 4))
            })
            .collect();
        drop(table);
        for &mut (zoom, ref mut scan) in &mut scans {
            for chunk in batch.chunks(40) {
                let mut rows = vec![true; chunk.len() * filters.len()];
                let mut ctx = EvalContext::at_zoom(zoom);
                scan.evaluate_many(chunk, &mut rows).unwrap();
                #[cfg(feature = "internal-testing")]
                assert_eq!(scan.evaluate_many_counted(chunk, &mut rows.clone()).unwrap(), chunk.len() - 3);
                for (row, feature) in rows.chunks_exact(filters.len()).zip(chunk) {
                    ctx.set_feature(feature);
                    for (hit, filter) in row.iter().zip(&filters) {
                        assert_eq!(*hit, filter.evaluate(&ctx).is_truthy());
                    }
                }
            }
        }
        drop(batch);
        assert!(weak.upgrade().is_none());
    }
}

#[test]
fn script_support_is_checked_on_each_matching_path() {
    let [filter] = filters([json!(["all", ["has", "kind"], ["is-supported-script", ["string", ["get", "kind"]]]])]);
    assert!(filter.filter_inputs().is_none());
    let plan = FilterPlan::new(&[filter]);
    let mut batch = features(vec![Value::from("दिल्ली")], 64);
    batch.push(Feature::default());
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let check = |text: &str| {
        assert_eq!(text, "दिल्ली");
        calls.store(calls.load(std::sync::atomic::Ordering::Relaxed) + 1, std::sync::atomic::Ordering::Relaxed);
        calls.load(std::sync::atomic::Ordering::Relaxed) % 2 == 1
    };
    let ctx = EvalContext::default().with_supported_script(&check);
    let mut rows = [false; 65];
    plan.evaluate_many(&ctx, &batch, &mut rows).unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 64);
    assert_eq!(rows, std::array::from_fn(|i| i < 64 && i % 2 == 0));
    plan.evaluate_many(&EvalContext::default(), &batch, &mut rows).unwrap();
    assert_eq!(rows, std::array::from_fn(|i| i < 64));
}

#[test]
fn interleaved_masks_keep_row_positions_and_image_order() {
    let mut expressions: Vec<_> = (0..70)
        .map(|i| {
            let key = if i % 2 == 0 { "unused" } else { "kind" };
            Arc::new(compile_filter(&json!(["!=", ["get", key], i]), None).unwrap())
        })
        .collect();
    // Exercise callbacks before, between and after the batch candidates.
    for (i, name) in [(0, "z"), (45, "a"), (72, "last")] {
        expressions
            .insert(i, Arc::new(compile_filter(&json!(["==", ["to-string", ["image", name]], name]), None).unwrap()));
    }
    let plan = FilterPlan::new(&expressions);
    let batch = features(vec![Value::Number(1.), Value::Number(33.), Value::Number(69.)], 80);
    check(&plan, &expressions, &batch, 14.);
    let calls = std::sync::Mutex::new(Vec::new());
    let lookup = |name: &str| {
        calls.lock().unwrap().push(name.to_owned());
        true
    };
    let ctx = EvalContext::new(&batch[0]).with_image_lookup(&lookup);
    let mut row = vec![false; expressions.len()];
    plan.evaluate(&ctx, &mut row).unwrap();
    assert_eq!(*calls.lock().unwrap(), ["z", "a", "last"]);
    assert!(row[0] && row[45] && row[72]);
    assert!(!row[2]);
}

#[test]
fn string_ordering_filters_cache_ranks_per_dictionary_and_rebind() {
    let filters = filters([
        json!(["all", ["in", "kind", "rail"], [">=", "code", "4021700000"], ["<", "code", "4021800000"]]),
        // Same property read by both equality (`Property`) and ordering (`PropertyOrder`),
        // with literals given in reverse order to exercise threshold shifting.
        json!(["all", ["<=", "code", "40217\u{E000}"], [">=", "code", "40217\u{1F600}"], ["!=", "code", "4021750000"]]),
        json!(["==", "code", "4021700000"]),
    ]);
    let plan = FilterPlan::new(&filters);
    let make_batch = |codes: Vec<Value>| {
        let keys: Vec<_> = vec!["kind".into(), "code".into(), "unused".into()];
        let mut values = vec![Value::from("rail"), Value::from("road")];
        let base = values.len() as u32;
        values.extend(codes);
        let code_count = values.len() - base as usize;
        let mut indices = Vec::new();
        let mut ranges = Vec::new();
        for i in 0..80 {
            let start = indices.len() as u32;
            indices.extend([0, (i % 2) as u32, 2, 0]);
            if i % 9 != 0 {
                // Earlier value for "code" is overwritten by the later valid tag; invalid indices are skipped.
                indices.extend([1, base, 1, base + (i % code_count) as u32, 1, u32::MAX, u32::MAX, 0]);
            }
            ranges.push(start..indices.len() as u32);
        }
        let table = Arc::new(TagTable::new(keys, values, indices));
        ranges.into_iter().map(|r| Feature::new(Properties::tags(table.clone(), r))).collect::<Vec<_>>()
    };
    let tile_a = make_batch(vec![
        Value::from("4021699999"),
        Value::from("4021700000"),
        Value::from("4021750000"),
        Value::from("40217\u{1F600}"),
        Value::from("40217\u{E000}"),
        Value::from("4021800000"),
        Value::Number(4021700000.),
        Value::Bool(true),
        Value::Null,
    ]);
    // Second dictionary puts different strings at the same value indices to catch stale rank caches.
    let tile_b = make_batch(vec![
        Value::from("4021800000"),
        Value::from("40217\u{E000}"),
        Value::from("40217\u{1F600}"),
        Value::from("4021700000"),
        Value::from("0000000000"),
    ]);
    let mut mixed = tile_a.clone();
    mixed.push(Feature::default());
    mixed.extend(tile_b);
    mixed.extend(tile_a);
    check(&plan, &filters, &mixed, 12.);
}

#[test]
fn string_ordering_filters_fall_back_on_wide_tag_dictionaries() {
    let filters = filters([
        json!(["all", ["==", "a", "hit"], [">=", "b", "m"], ["<", "c", "m"], [">", "d", "m"]]),
        json!(["<=", "b", "z"]),
    ]);
    let plan = FilterPlan::new(&filters);
    // Wide key list (`keys * order_fields >= 256`) and wide value list (`> MAX_VALUES = 2048`)
    // exercise the hash-based slot lookup and uncached rank/string-id fallback paths in `fill_ordered`.
    let mut keys: Vec<Arc<str>> = vec!["a".into(), "b".into(), "c".into(), "d".into()];
    keys.extend((0..90).map(|i| Arc::from(format!("extra_{i}"))));
    let mut values: Vec<Value> = (0..2050).map(|i| Value::from(format!("v{i:04}"))).collect();
    values[0] = Value::from("hit");
    values[1] = Value::from("a");
    values[2] = Value::from("m");
    values[3] = Value::from("z");
    values[4] = Value::Number(1.);
    let mut indices = Vec::new();
    let mut ranges = Vec::new();
    for i in 0..80 {
        let start = indices.len() as u32;
        indices.extend([0, (i % 2) as u32, 1, (i % 5) as u32, 2, ((i + 1) % 5) as u32, 3, ((i + 2) % 5) as u32, 10, 0]);
        ranges.push(start..indices.len() as u32);
    }
    let table = Arc::new(TagTable::new(keys, values, indices));
    let batch: Vec<_> = ranges.into_iter().map(|r| Feature::new(Properties::tags(table.clone(), r))).collect();
    check(&plan, &filters, &batch, 12.);
}
