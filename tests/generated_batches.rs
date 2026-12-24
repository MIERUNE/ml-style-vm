#![cfg(feature = "internal-testing")]
use ml_style_vm::GeometryType;
use ml_style_vm::{
    EvalContext, Feature, Properties, TagTable, Value, compile_filter,
    plan::{FilterBatch, FilterPlan, FilterSet},
    style::{Paint, Style},
};
use proptest::prelude::*;
use serde_json::json;
use std::sync::Arc;

proptest! {
    #[test]
    fn batches_agree_with_tree(
        rules in prop::collection::vec((0u8..6,0u8..10,any::<bool>()), 2..42),
        values in prop::collection::vec(0u8..16, 1..24),
        stop in 1u8..18, scale in 1u8..8,
        grouped in any::<bool>(),
    ) {
        check_batches(&rules, &values, stop, scale, grouped)?;
    }
}

fn check_batches(
    rules: &[(u8, u8, bool)],
    values: &[u8],
    stop: u8,
    scale: u8,
    grouped: bool,
) -> Result<(), proptest::test_runner::TestCaseError> {
    let filters: Vec<_> = rules
        .iter()
        .map(|&(op, v, _)| {
            let expr = match op {
                0 => json!(["==", ["get", "v"], v]),
                1 => json!(["match", ["get", "v"], [v, v + 10], true, false]),
                2 => json!(["all", ["has", "v"], [">=", ["get", "v"], v]]),
                3 => json!(["step", ["zoom"], ["has", "v"], stop, ["==", ["get", "v"], v]]),
                4 => json!(["==", ["get", "v"], "road"]),
                _ => json!(["any", ["==", ["get", "v"], v], ["==", ["geometry-type"], "Point"]]),
            };
            Arc::new(compile_filter(&expr, None).unwrap())
        })
        .collect();
    let plan = FilterPlan::new(&filters);
    let batches = FilterBatch::compile(&filters.iter().map(Arc::as_ref).collect::<Vec<_>>());
    let doc = Style::parse_lenient(json!({"version":8,"layers":[{"id":"l","type":"line","paint":{
        "line-width":["interpolate",["linear"],["zoom"],0,["number",["get","v"]],stop,["*",scale,["number",["get","v"]]]],
        "line-opacity":["case",["==",["get","v"],scale],0.25,0.75]
    }}]}));
    let layer = &doc.layers()[0];
    let line = layer.try_property_plan([Paint::LineWidth, Paint::LineOpacity]).unwrap();
    let mut dictionary: Vec<_> = (0..10).map(|v| json!(v)).collect();
    dictionary.extend([json!(null), json!("road"), json!(true), json!(-0.0), json!("1")]);
    // 15 denotes a missing property.
    let table = Arc::new(TagTable::new(
        vec!["v".into()],
        dictionary.iter().map(Value::from_json).collect(),
        values.iter().flat_map(|&v| [0, v as u32]).collect(),
    ));
    let tagged = |table: &Arc<TagTable>, i: usize, geometry_type| {
        let start = i as u32 * 2;
        let end = if values[i] == 15 { start } else { start + 2 };
        Feature::new(Properties::tags(table.clone(), start..end)).with_geometry_type(geometry_type)
    };
    let mut features = Vec::new();
    if grouped {
        // Long runs with repeated indices exercise row reuse. The same index
        // means something different after a dictionary change.
        let mut rotated: Vec<_> = dictionary.iter().map(Value::from_json).collect();
        rotated.rotate_left(1);
        let other =
            Arc::new(TagTable::new(vec!["v".into()], rotated, values.iter().flat_map(|&v| [0, v as u32]).collect()));
        for dictionary in [&table, &other, &table] {
            for i in 0..32 {
                let geom = if i % 4 < 2 { GeometryType::LineString } else { GeometryType::Point };
                features.push(tagged(dictionary, (i / 4) % values.len(), geom));
            }
        }
    } else {
        for (i, &v) in values.iter().enumerate() {
            let props = dictionary.get(v as usize).map_or_else(|| json!({}), |n| json!({"v":n}));
            let Value::Object(obj) = Value::from_json(&props) else { unreachable!() };
            let geom = if v % 2 == 0 { GeometryType::LineString } else { GeometryType::Point };
            features.push(Feature::new(Properties::Object(obj)).with_geometry_type(geom));
            features.push(tagged(&table, i, geom));
        }
    }
    let width = layer.paint("line-width");
    let mut cached = width.scan();
    let edge = stop as f64;
    for z in [edge - 0.5, edge.next_down(), edge, edge.next_up(), edge - 0.5] {
        let mut ctx = EvalContext::default();
        ctx.set_zoom(z);
        let mut filter_scan = plan.scan(ctx.environment());
        let mut many = vec![true; features.len() * filters.len()];
        plan.evaluate_many(&ctx, &features, &mut many).unwrap();
        let mut scan = line.scan(ctx.environment());
        for (feature, row) in features.iter().zip(many.chunks_exact(filters.len())) {
            ctx.set_feature(feature);
            let expected =
                filters.iter().map(|f| matches!(f.evaluate_tree(&ctx), Ok(Value::Bool(true)))).collect::<Vec<_>>();
            prop_assert_eq!(row, &expected);
            let mut single = vec![false; filters.len()];
            plan.evaluate(&ctx, &mut single).unwrap();
            prop_assert_eq!(&single, &expected);
            single.iter_mut().for_each(|v| *v = !*v);
            filter_scan.evaluate(feature, &mut single).unwrap();
            #[cfg(feature = "internal-testing")]
            {
                let mut counted = vec![false; single.len()];
                prop_assert_eq!(
                    filter_scan.evaluate_counted(feature, &mut counted),
                    plan.evaluate_counted(&ctx, &mut counted.clone())
                );
                prop_assert_eq!(&counted, &single);
            }
            prop_assert_eq!(&single, &expected);
            for (range, batch) in &batches {
                let result = batch.evaluate(z, feature.geometry_type.unwrap(), &feature.properties);
                let mut set = FilterSet::default();
                let mut any = false;
                for (i, slot) in range.clone().zip(batch.slots()) {
                    if rules[i].2 {
                        set.insert(slot);
                        any |= expected[i];
                    }
                    if let Some(b) = result.get(slot) {
                        prop_assert_eq!(b, expected[i]);
                    }
                }
                if let Some(indices) = result.matching_indices() {
                    let matches: Vec<_> =
                        expected[range.clone()].iter().enumerate().filter_map(|(i, &b)| b.then_some(i)).collect();
                    prop_assert_eq!(indices.collect::<Vec<_>>(), matches);
                    prop_assert_eq!(result.may_match(&set), any);
                } else {
                    prop_assert!(result.may_match(&set));
                }
            }
            let reference = |key: &'static str| {
                let e = layer.paint(key).as_expression().unwrap();
                e.evaluate_tree(&ctx).ok().and_then(|v| v.as_f64()).map(f64::to_bits)
            };
            let expected_width = reference("line-width");
            let defaulted = expected_width
                .or_else(|| width.evaluate(&EvalContext::at_zoom(z).with_feature(feature)).as_f64().map(f64::to_bits));
            prop_assert_eq!(
                cached.evaluate(&EvalContext::at_zoom(z).with_feature(feature)).as_f64().map(f64::to_bits),
                defaulted
            );
            let values = scan.evaluate(feature).unwrap();
            prop_assert_eq!(values[0].as_f64().map(f64::to_bits), defaulted);
            if let Some(opacity) = reference("line-opacity") {
                prop_assert_eq!(values[1].as_f64().unwrap().to_bits(), opacity);
            }
        }
    }
    Ok(())
}

proptest! {
    #[test]
    fn dictionary_width_preserves_filter_rows(
        rows in prop::collection::vec(prop::array::uniform8(0u8..4), 2..9),
        offset in 0usize..8,
    ) {
        check_dictionary_width(&rows, offset)?;
    }
}

fn check_dictionary_width(rows: &[[u8; 8]], offset: usize) -> Result<(), proptest::test_runner::TestCaseError> {
    let compile = |input| Arc::new(compile_filter(&input, None).unwrap());
    let mut filters: Vec<_> = (0..8).map(|i| compile(json!(["==", ["get", format!("k{i}")], 1]))).collect();
    filters.push(compile(json!(["has", "absent"])));
    for ty in ["Point", "LineString", "Polygon", "Unknown", "MultiLineString"] {
        filters.push(compile(json!(["==", ["geometry-type"], ty])));
    }
    let plan = FilterPlan::new(&filters);
    let mut features = Vec::new();
    // Nine queried fields plus geometry use 56 or 65 bits. Keep property
    // values identical across both runs while changing their dictionary IDs.
    for size in [63, 127] {
        let mut keys: Vec<_> = (0..8).map(|i| format!("k{}", (i + offset) % 8).into()).collect();
        let mut values: Vec<_> = vec![Value::Null; size];
        let mut indices = Vec::new();
        keys.push("unused".into());
        values[0] = Value::Number(0.);
        values[size - 1] = Value::Number(1.);
        let mut ranges = Vec::new();
        for row in rows {
            let start = indices.len() as u32;
            // The dictionary includes an unqueried field and lacks "absent".
            indices.extend([8, (size - 1) as u32]);
            for (key, &v) in row.iter().enumerate() {
                let index = match v {
                    0 => continue,
                    1 => 0,
                    2 => size - 1,
                    _ => 1,
                };
                indices.extend([key as u32, index as u32]);
            }
            ranges.push((start, indices.len() as u32));
        }
        let table = Arc::new(TagTable::new(keys, values, indices));
        for i in 0..48 {
            let (start, end) = ranges[(i / 4) % ranges.len()];
            let geometry_type = match i {
                32..=35 => Some(GeometryType::Unknown),
                _ => [None, Some(GeometryType::Point), Some(GeometryType::LineString), Some(GeometryType::Polygon)]
                    [(i / 2) % 4],
            };
            features.push({
                let mut input = Feature::new(Properties::tags(table.clone(), start..end));
                input.geometry_type = geometry_type;
                input
            });
        }
    }
    let mut ctx = EvalContext::default();
    ctx.set_zoom(0.);
    let mut output = vec![true; features.len() * filters.len()];
    plan.evaluate_many(&ctx, &features, &mut output).unwrap();
    for (i, (f, row)) in features.iter().zip(output.chunks_exact(filters.len())).enumerate() {
        ctx.set_feature(f);
        for (j, filter) in filters.iter().enumerate() {
            let expected = matches!(filter.evaluate_tree(&ctx), Ok(Value::Bool(true)));
            prop_assert_eq!(row[j], expected, "row {}, filter {}", i, j);
        }
    }
    let (packed, wide) = output.split_at(output.len() / 2);
    prop_assert_eq!(packed, wide);
    Ok(())
}

proptest! {
    #[test]
    fn changing_state_and_zoom_preserves_line_results(
        samples in prop::collection::vec((prop::option::of(-100i16..100), 0u8..40), 1..16),
    ) {
        use ml_style_vm::style::Paint;
        let doc = Style::parse_lenient(json!({"layers":[{"id":"road","type":"line","paint":{
            "line-width":["number",["get","width"]],
            "line-opacity":["number",["get","opacity"]],
            "line-offset":["interpolate",["linear"],["zoom"],0,0,16,["number",["feature-state","offset"],2]]
        }}]}));
        let layer = &doc.layers()[0];
        let offset = layer.paint(Paint::LineOffset);
        let expr = offset.as_expression().unwrap();
        let plan = layer.try_property_plan([Paint::LineOffset]).unwrap();
        let mut numbers = offset.scan();
        let table = TagTable::new(
            vec!["width".into(), "opacity".into()],
            vec![Value::Number(3.), Value::Number(0.5)],
            vec![0, 0, 1, 1],
        );
        let feature = Feature::new(Properties::tags(Arc::new(table), 0..4));
        for (value, half_zoom) in samples {
            let mut state = ml_style_vm::Object::new();
            if let Some(v) = value {
                state.insert("offset".into(), Value::Number(f64::from(v)));
            }
            for z in [8., f64::from(half_zoom) / 2., 8.] {
                let ctx = EvalContext::at_zoom(z).with_feature_and_state(&feature, &state);
let mut properties=plan.scan(ctx.environment());
                let expected = expr.evaluate_tree(&ctx).unwrap().as_f64().unwrap().to_bits();
                prop_assert_eq!(properties.evaluate_with_state(&feature,&state).unwrap()[0].as_f64().unwrap().to_bits(), expected);
                prop_assert_eq!(numbers.evaluate(&ctx).as_f64().unwrap().to_bits(), expected);
            }
        }
    }
}
