use super::*;
use crate::{plan::LayerPlan, style::Style};

#[test]
fn typed_constant_outputs_require_shared_values_for_reuse() {
    use crate::value::{Formatted, ProjectionDefinition};

    let constants = || {
        [
            Value::Formatted(Arc::new(Formatted::from(String::from("station")))),
            Value::NumberArray(Arc::from([1., 2.])),
            Value::image("station".into(), true),
            Value::ProjectionDefinition(Arc::new(ProjectionDefinition {
                from: "mercator".into(),
                to: "globe".into(),
                transition: 0.5,
            })),
            Value::Collator(Arc::new(crate::Collator {
                case_sensitive: true,
                diacritic_sensitive: false,
                locale: None,
            })),
        ]
        .map(PropertyValue::from)
    };
    let original = constants();
    let plan = PropertyPlan::new(&original);
    for (i, replacement) in constants().iter().enumerate() {
        assert!(plan.matches_output(i, &original[i].clone()));
        assert!(!plan.matches_output(i, replacement));
    }
    let summary = format!("{plan:?}");
    assert!(summary.contains("outputs: 5") && !summary.contains("station"));
}

#[test]
fn borrowed_property_rows_remain_correct_at_the_cache_limit() {
    let doc = Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"line","type":"line","paint":{
            "line-width":["+",["number",["get","w"],0],["number",["get","d"],0]],
            "line-offset":["number",["get","d"],0]}}
    ]}));
    let plan = doc.layers()[0].try_property_plan([Paint::LineWidth, Paint::LineOffset]).unwrap();
    let mut scan = plan.scan(&Environment::default());
    let table = Arc::new(TagTable::new(
        vec!["w".into(), "d".into()],
        (0..=MAX_ROWS).map(|i| Value::Number(i as f64)).collect(),
        (0..=MAX_ROWS as u32).flat_map(|i| [0, i, 1, 1]).collect(),
    ));
    // Warm one entry, fill the cache, then alternate between a hit and an uncached row.
    for i in [0; 4].into_iter().chain(1..=MAX_ROWS).chain([0, MAX_ROWS]) {
        let start = 4 * i as u32;
        let feature = Feature::new(Properties::tags(table.clone(), start..start + 4));
        let row = scan.evaluate(&feature).unwrap();
        assert_eq!(row[0].as_f64(), Some(i as f64 + 1.));
        assert_eq!(row[1].as_f64(), Some(1.));
    }
    assert_eq!(scan.cache.offsets.len(), MAX_ROWS);
    assert_eq!(scan.cache.values.len(), MAX_ROWS * plan.output_count());
}

#[test]
fn line_paint_cache_distinguishes_all_seven_attributes() {
    let doc = Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"roads","type":"line","paint":{
            "line-width":["+",["number",["get","a"],0],["number",["get","b"],0],
                ["number",["get","c"],0],["number",["get","d"],0]],
            "line-gap-width":["+",["number",["get","e"],0],["number",["get","f"],0],
                ["number",["get","g"],0]],
            "line-offset":["number",["get","h"],0]}}
    ]}));
    let layer = &doc.layers()[0];
    let plan = layer.property_plan([Paint::LineWidth, Paint::LineGapWidth]);
    let mut scan = plan.scan(&Environment::default());
    let table = Arc::new(TagTable::new(
        ["a", "b", "c", "d", "e", "f", "g", "h"].map(Into::into).into(),
        vec![Value::Number(1.)],
        (0..8).flat_map(|i| [i, 0]).collect(),
    ));
    // Warm an all-missing row. A value at dictionary index zero in any
    // single slot must select a different row, including the final slot.
    let missing = Feature::new(Properties::tags(table.clone(), 0..0));
    for _ in 0..4 {
        scan.evaluate(&missing).unwrap();
    }
    assert!(scan.cache.reused);
    for i in 0..7 {
        let f = Feature::new(Properties::tags(table.clone(), 2 * i..2 * i + 2));
        let row = scan.evaluate(&f).unwrap();
        assert_eq!(row[0].as_f64(), Some(if i < 4 { 1. } else { 0. }));
        assert_eq!(row[1].as_f64(), Some(if i < 4 { 0. } else { 1. }));
    }
    assert_eq!(scan.cache.offsets.len(), 8);
    let wider = layer.property_plan([Paint::LineWidth, Paint::LineGapWidth, Paint::LineOffset]);
    assert!(!wider.reuse_rows);
}

#[test]
fn property_rows_follow_dictionary_changes_and_skip_feature_state() {
    let doc = Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"a","type":"line","paint":{
            "line-width":["+",["number",["get","w"],0],["number",["get","d"],0]],
            "line-offset":["number",["get","d"],0],
            "line-blur":["number",["feature-state","blur"],0]}}
    ]}));
    let layer = &doc.layers()[0];
    let plan = layer.try_property_plan([Paint::LineWidth, Paint::LineOffset]).unwrap();
    let mut scan = plan.scan(&Environment::at_zoom(3.));
    let table = |w| {
        Arc::new(TagTable::new(
            vec!["w".into(), "d".into()],
            vec![Value::Number(w), Value::Number(2.)],
            vec![0, 0, 1, 1, 0, 1],
        ))
    };
    let first = table(5.);
    for (dict, width) in [(first.clone(), 7.), (table(10.), 12.), (first, 7.)] {
        let f = Feature::new(Properties::tags(dict.clone(), 0..4));
        for _ in 0..4 {
            assert_eq!(scan.evaluate(&f).unwrap()[0].as_f64(), Some(width));
        }
        assert!(scan.cache.reused);
        assert_eq!(scan.cache.offsets.len(), 1);
        let missing = Feature::new(Properties::tags(dict.clone(), 0..2));
        let duplicate = Feature::new(Properties::tags(dict, 0..6));
        for _ in 0..2 {
            assert_eq!(scan.evaluate(&missing).unwrap()[0].as_f64(), Some(width - 2.));
            assert_eq!(scan.evaluate(&duplicate).unwrap()[0].as_f64(), Some(4.));
            assert_eq!(scan.evaluate(None).unwrap()[0].as_f64(), Some(0.));
            assert_eq!(scan.evaluate(&f).unwrap()[0].as_f64(), Some(width));
        }
    }
    let plan = layer.try_property_plan([Paint::LineWidth, Paint::LineBlur]).unwrap();
    let mut scan = plan.scan(&Environment::at_zoom(3.));
    let f = Feature::new(Properties::tags(table(5.), 0..4));
    for blur in [1., 2., 1., 3., 2.] {
        let state = crate::Object::from_iter([("blur".into(), Value::Number(blur))]);
        assert_eq!(scan.evaluate_with_state(&f, &state).unwrap()[1].as_f64(), Some(blur));
    }
    assert!(scan.cache.values.is_empty());
}

#[test]
fn single_key_global_state_expression_uses_tag_dictionary_memo() {
    use serde_json::json;
    let doc = Style::parse_lenient(json!({
        "state": {"scale": {"default": 2}},
        "layers": [{
            "id": "roads",
            "type": "line",
            "paint": {
                "line-width": ["*", ["number", ["get", "w"], 1], ["number", ["global-state", "scale"], 1]]
            }
        }]
    }));
    let plan = doc.layers()[0].try_property_plan([Paint::LineWidth]).unwrap();
    assert!(matches!(plan.programs[0].memo, Memo::Tag(0)));

    let table = Arc::new(TagTable::new(vec!["w".into()], vec![Value::Number(3.), Value::Number(5.)], vec![0, 0, 0, 1]));
    let f0 = Feature::new(Properties::tags(table.clone(), 0..2));
    let f1 = Feature::new(Properties::tags(table, 2..4));

    let mut default_scan = plan.scan(&Environment::at_zoom(12.));
    assert_eq!(default_scan.evaluate(&f0).unwrap()[0].as_f64(), Some(6.));
    assert_eq!(default_scan.evaluate(&f0).unwrap()[0].as_f64(), Some(6.));
    assert_eq!(default_scan.evaluate(&f1).unwrap()[0].as_f64(), Some(10.));
    assert_eq!(default_scan.rows.states[0].dictionary.len(), 2);

    let override_state = crate::GlobalState::from_values(&json!({"scale": 4})).unwrap();
    let mut override_scan = plan.scan(&Environment::at_zoom(12.).with_global_state(override_state));
    assert_eq!(override_scan.evaluate(&f0).unwrap()[0].as_f64(), Some(12.));
    assert_eq!(override_scan.evaluate(&f1).unwrap()[0].as_f64(), Some(20.));
}

#[test]
fn continuous_color_scan_reuses_exclusive_arc_without_aliasing() {
    use serde_json::json;
    let doc = Style::parse_lenient(json!({
        "layers": [{
            "id": "ramp",
            "type": "fill",
            "paint": {
                "fill-color": ["interpolate", ["linear"], ["number", ["get", "x"], 0], 0, "#000000", 1, "#ffffff"]
            }
        }]
    }));
    let layer = &doc.layers()[0];
    let plan = layer.try_property_plan([Paint::FillColor]).unwrap();
    let count = 128u32;
    let values = (0..count).map(|i| Value::Number(f64::from(i) / f64::from(count))).collect();
    let tags = (0..count).flat_map(|i| [0, i]).collect();
    let table = Arc::new(TagTable::new(vec!["x".into()], values, tags));
    let features: Vec<_> =
        (0..count).map(|i| Feature::new(Properties::tags(table.clone(), 2 * i..2 * i + 2))).collect();

    let mut scan = plan.scan(&Environment::at_zoom(10.));
    // Fill the 64-entry per-tag dictionary cache first.
    for f in &features[..64] {
        assert!(matches!(scan.evaluate(f).unwrap(), [Value::Color(_)]));
    }
    // Uncached continuous features reuse one exclusive Arc<Color> allocation.
    let Value::Color(first) = &scan.evaluate(&features[64]).unwrap()[0] else { panic!() };
    let reused_ptr = Arc::as_ptr(first);
    for (offset, f) in features[65..100].iter().enumerate() {
        let Value::Color(c) = &scan.evaluate(f).unwrap()[0] else { panic!() };
        assert_eq!(Arc::as_ptr(c), reused_ptr);
        let expected = f64::from(65 + offset as u32) / f64::from(count);
        assert!((c.rgba()[0] - expected).abs() < 1e-12);
    }

    // Interleaving a dictionary cache hit preserves the exclusive slot for the next uncached feature.
    let Value::Color(cached) = &scan.evaluate(&features[0]).unwrap()[0] else { panic!() };
    assert_ne!(Arc::as_ptr(cached), reused_ptr);
    let Value::Color(after_hit) = &scan.evaluate(&features[100]).unwrap()[0] else { panic!() };
    assert_eq!(Arc::as_ptr(after_hit), reused_ptr);

    // Retaining a result prevents in-place mutation and allocates a fresh slot instead.
    let retained = scan.evaluate(&features[101]).unwrap()[0].clone();
    let Value::Color(retained_color) = &retained else { panic!() };
    let retained_rgba = retained_color.rgba();
    let Value::Color(next) = &scan.evaluate(&features[102]).unwrap()[0] else { panic!() };
    assert_ne!(Arc::as_ptr(next), Arc::as_ptr(retained_color));
    assert_eq!(retained_color.rgba(), retained_rgba);

    // LayerScan shares the same PropertyRows slot reuse.
    let layer_plan = LayerPlan::new(doc.layers(), [Paint::FillColor]).unwrap();
    let mut layer_scan = layer_plan.scan(&Environment::at_zoom(10.));
    for f in &features[..64] {
        layer_scan.evaluate(f, |_, _| {}).unwrap();
    }
    let mut layer_ptr = core::ptr::null();
    layer_scan
        .evaluate(&features[64], |_, row| {
            let Value::Color(c) = &row[0] else { panic!() };
            layer_ptr = Arc::as_ptr(c);
        })
        .unwrap();
    for f in &features[65..80] {
        layer_scan
            .evaluate(f, |_, row| {
                let Value::Color(c) = &row[0] else { panic!() };
                assert_eq!(Arc::as_ptr(c), layer_ptr);
            })
            .unwrap();
    }
}
