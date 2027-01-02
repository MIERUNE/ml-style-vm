//! Allocation budgets for warmed evaluation, isolated from library and benchmark builds.
//! The verification backend also evaluates a reference tree and has different costs.
#![cfg(all(feature = "std", not(feature = "internal-verify-vm"), not(target_arch = "wasm32")))]

use ml_style_vm::{
    EvalContext, Feature, Properties, TagTable, Value, compile_expression, compile_filter,
    plan::FilterPlan,
    style::{CompiledLayers, Layout as StyleLayout, Paint},
};
use serde_json::json;
use std::{hint::black_box, sync::Arc};

#[path = "support/allocations.rs"]
mod allocations;
use allocations::measure;

#[cfg(not(feature = "intl-collator"))]
#[test]
fn common_collation_inputs_stay_inline() {
    for (locale, left, right) in [
        ("en", "road", "Road"),
        ("en", "café", "cafe\u{301}"),
        ("de", "Ärger", "Aerger"),
        ("sv", "Åmål", "A\u{30a}ma\u{30a}l"),
        ("ja", "東京都", "東京駅"),
        ("ja", "ガ", "カ\u{3099}"),
        ("ko", "한", "한"),
        ("en", "\u{1f82}", "α\u{313}\u{300}\u{345}"),
        ("en", "é\u{327}\u{301}\u{301}\u{301}\u{301}\u{301}\u{301}", "e"),
    ] {
        let mut collator = ml_style_vm::Collator::default();
        collator.locale = Some(locale.into());
        collator.case_sensitive = true;
        collator.diacritic_sensitive = true;
        let counts = measure(left, || {
            black_box(collator.compare(black_box(left), black_box(right)));
        });
        assert_eq!(counts, (0, 0), "{left:?}");
    }
}

#[test]
fn constructing_a_feature_with_shared_properties_does_not_allocate() {
    let properties = Properties::default();
    let counts = measure("feature construction", || {
        let _ = black_box(Feature::new(properties.clone()));
    });
    assert_eq!(counts, (0, 0));
}

#[test]
fn warmed_feature_evaluation() {
    assert!(
        measure("counter check", || {
            black_box(vec![1u8; 256]);
        })
        .1 >= 256
    );
    let style = json!({"version":8,"sources":{"s":{"type":"vector","tiles":["local://tiles"]}},
        "layers":[{"id":"roads","source":"s","source-layer":"roads","type":"line",
            "paint":{"line-width":["step",["number",["get","rank"]],1,5,3],"line-color":["match",["get","class"],"road","red","blue"]}}]});
    measure("compile layers", || {
        black_box(CompiledLayers::compile(&style));
    });
    let (layers, diagnostics) = CompiledLayers::compile(&style);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let paint = layers[0].try_property_plan([Paint::LineWidth, Paint::LineColor]).unwrap();
    let filters = [json!(["==", ["get", "class"], "road"]), json!([">", ["get", "rank"], 5])]
        .map(|f| Arc::new(compile_filter(&f, None).unwrap()));
    let plan = FilterPlan::new(&filters);
    let label =
        compile_expression(&json!(["concat", "road: ", ["get", "class"]]), &json!({"type": "string"}), None).unwrap();
    let table = Arc::new(TagTable::new(
        vec!["class".into(), "rank".into()],
        vec!["road".into(), "path".into(), Value::Number(3.), Value::Number(8.)],
        vec![0, 0, 1, 2, 0, 1, 1, 3],
    ));
    let tags = [0, 4].map(|i| Feature::new(Properties::tags(table.clone(), i..i + 4)));
    let objects = tags.each_ref().map(|f| Feature::new(Properties::Object(f.properties.to_object())));
    let ctx = EvalContext::at_zoom(12.);
    for (name, rows) in [("object", objects), ("tags", tags)] {
        let mut scan = plan.scan(ctx.environment());
        let mut properties = paint.scan(ctx.environment());
        let mut out = [false; 2];
        // Generated text may allocate. Report the cost without fixing an allocator-specific budget.
        measure(&format!("{name} labels"), || {
            for i in 0..10_000 {
                let input = ctx.clone().with_feature(black_box(&rows[i % 2]));
                black_box(label.evaluate(&input));
            }
        });
        let direct = measure(&format!("{name} direct"), || {
            for i in 0..10_000 {
                let input = ctx.clone().with_feature(black_box(&rows[i % 2]));
                assert_eq!(filters[0].evaluate(&input).is_truthy(), i % 2 == 0);
            }
        });
        let batch = measure(&format!("{name} filters"), || {
            for i in 0..10_000 {
                scan.evaluate(black_box(&rows[i % 2]), &mut out).unwrap();
                assert_eq!(out, [i % 2 == 0, i % 2 != 0]);
            }
        });
        let features: Vec<_> = rows.iter().cycle().take(10_000).cloned().collect();
        let mut results = vec![false; features.len() * filters.len()];
        let many = measure(&format!("{name} evaluate_many"), || {
            scan.evaluate_many(black_box(&features), &mut results).unwrap();
        });
        assert!(results.as_chunks::<4>().0.iter().all(|v| *v == [true, false, false, true]));
        let values = measure(&format!("{name} paint"), || {
            for i in 0..10_000 {
                let row = properties.evaluate(black_box(&rows[i % 2])).unwrap();
                assert_eq!(row[0].as_f64(), Some(if i % 2 == 0 { 1. } else { 3. }));
            }
        });
        assert_eq!([direct, batch, many, values], [(0, 0); 4], "{name}");
    }
}

#[test]
fn warmed_text_field_evaluation() {
    let style = json!({
        "version": 8,
        "sources": {"s": {"type": "vector", "tiles": ["local://tiles"]}},
        "layers": [
            {
                "id": "single-key",
                "source": "s",
                "source-layer": "poi",
                "type": "symbol",
                "layout": {"text-field": ["get", "name"]}
            },
            {
                "id": "coalesce",
                "source": "s",
                "source-layer": "poi",
                "type": "symbol",
                "layout": {"text-field": ["coalesce", ["get", "name_en"], ["get", "name"], ""]}
            },
            {
                "id": "americana",
                "source": "s",
                "source-layer": "poi",
                "type": "symbol",
                "layout": {
                    "text-field": [
                        "let", "n", ["coalesce", ["get", "name_en"], ["get", "name"], ""],
                        ["join", ["split", ["join", ["split", ["join", ["split", ["to-string", ["var", "n"]], ";"], "\n"], " - "], "\n"], "/"], "\n"]
                    ]
                }
            }
        ]
    });
    let (layers, diagnostics) = CompiledLayers::compile(&style);
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let single_plan = layers[0].try_property_plan([StyleLayout::TextField]).unwrap();
    let coalesce_plan = layers[1].try_property_plan([StyleLayout::TextField]).unwrap();
    let americana_plan = layers[2].try_property_plan([StyleLayout::TextField]).unwrap();
    let direct_coalesce = compile_expression(
        &json!(["coalesce", ["get", "name_en"], ["get", "name"], ""]),
        &json!({"type": "formatted"}),
        None,
    )
    .unwrap();

    let table = Arc::new(TagTable::new(
        vec!["name_en".into(), "name".into()],
        vec!["Main Street".into(), "大通り".into(), "A;B".into()],
        vec![0, 0, 1, 1, 1, 1, 1, 2],
    ));
    let named = [
        Feature::new(Properties::tags(table.clone(), 0..4)),
        Feature::new(Properties::tags(table.clone(), 4..6)),
        Feature::new(Properties::tags(table.clone(), 6..8)),
        Feature::new(Properties::tags(table, 0..0)),
    ];
    let empty_tags = Feature::new(Properties::tags(Arc::new(TagTable::new(vec![], vec![], vec![])), 0..0));
    let empty_obj = Feature::default();
    let ctx = EvalContext::at_zoom(14.);

    let empty_direct = measure("text-field empty direct", || {
        for f in [&empty_tags, &empty_obj] {
            let input = ctx.clone().with_feature(black_box(f));
            for _ in 0..5_000 {
                assert!(
                    matches!(direct_coalesce.evaluate(&input), Value::Formatted(f) if f.sections[0].text.is_empty())
                );
            }
        }
    });
    let mut single_scan = single_plan.scan(ctx.environment());
    let single_tags = measure("text-field single-key PropertyPlan", || {
        for i in 0..10_000 {
            let row = single_scan.evaluate(black_box(&named[i % 4])).unwrap();
            let expected = match i % 4 {
                0 | 1 => "大通り",
                2 => "A;B",
                _ => "",
            };
            assert!(matches!(&row[0], Value::Formatted(f) if f.sections[0].text == expected));
        }
    });
    let mut coalesce_scan = coalesce_plan.scan(ctx.environment());
    let coalesce_tags = measure("text-field coalesce PropertyPlan", || {
        for i in 0..10_000 {
            let row = coalesce_scan.evaluate(black_box(&named[i % 4])).unwrap();
            let expected = match i % 4 {
                0 => "Main Street",
                1 => "大通り",
                2 => "A;B",
                _ => "",
            };
            assert!(matches!(&row[0], Value::Formatted(f) if f.sections[0].text == expected));
        }
    });
    let mut americana_scan = americana_plan.scan(ctx.environment());
    let americana_tags = measure("text-field americana PropertyPlan", || {
        for i in 0..10_000 {
            let row = americana_scan.evaluate(black_box(&named[i % 4])).unwrap();
            let expected = match i % 4 {
                0 => "Main Street",
                1 => "大通り",
                2 => "A\nB",
                _ => "",
            };
            assert!(matches!(&row[0], Value::Formatted(f) if f.sections[0].text == expected));
        }
    });
    assert_eq!([empty_direct, single_tags, coalesce_tags, americana_tags], [(0, 0); 4]);
}

#[test]
#[cfg(feature = "internal-testing")]
fn warmed_paint_scan_reuses_storage_across_buckets() {
    use ml_style_vm::{
        Environment,
        internal_testing::{PaintColumn, PaintMode, PaintScan},
    };
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[
        {"id":"line","source":"s","type":"line","paint":{
            "line-width":["+",["number",["get","w"],0],["number",["get","d"],0]],
            "line-offset":["number",["get","d"],0]}}
    ]}));
    assert!(errors.is_empty(), "{errors:?}");
    let plan = layers[0].property_plan([Paint::LineWidth, Paint::LineOffset]);
    let table =
        TagTable::new(vec!["w".into(), "d".into()], vec![Value::Number(2.), Value::Number(3.)], vec![0, 0, 1, 1]);
    let feature = Feature::new(Properties::tags(Arc::new(table), 0..4));
    let env = Environment::at_zoom(14.);
    let mut width = [[0.; 2]; 8];
    let mut offset = [[0.; 2]; 8];
    let mut write = |scan: &mut PaintScan<'_, 2>| {
        scan.write(
            std::iter::repeat_n((&feature, None), 8),
            PaintMode::Direct,
            &mut [PaintColumn::Number(&mut width), PaintColumn::Number(&mut offset)],
        );
        assert_eq!(black_box(width[7]), [5.; 2]);
        assert_eq!(black_box(offset[7]), [3.; 2]);
    };
    measure("fresh paint scan", || write(&mut PaintScan::new(&plan, &env)));
    let mut scan = PaintScan::new(&plan, &env);
    assert_eq!(measure("reused paint scan", || write(&mut scan)), (0, 0));
}

#[test]
fn scalar_color_ramps_return_values_without_allocating() {
    let table = Arc::new(TagTable::new(vec!["x".into()], vec![Value::Number(0.5)], vec![0, 0]));
    let f = Feature::new(Properties::tags(table, 0..2));
    let mut ctx = EvalContext::new(&f);
    for input in [json!(["zoom"]), json!(["number", ["get", "x"]])] {
        let e = compile_expression(
            &json!(["interpolate", ["linear"], input, 0, "red", 1, "blue"]),
            &json!({"type":"color"}),
            None,
        )
        .unwrap();
        let counts = measure("direct color", || {
            for i in 0..1024 {
                ctx.set_zoom(i as f64 / 1023.);
                black_box(e.evaluate_color(&ctx).unwrap());
            }
        });
        assert_eq!(counts, (0, 0));
    }
}

#[cfg(feature = "internal-testing")]
#[test]
fn matcher_fallback_borrows_input_rows() {
    use ml_style_vm::{GeometryType, internal_testing::Matcher};

    // Reading geometry type disables the single-key tag shortcut. No output
    // indices are needed, so a temporary per-input buffer would dominate.
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[
        {"id":"points","type":"circle","source":"s",
         "filter":["all",["==",["geometry-type"],"Point"],["has","rank"]]}
    ]}));
    assert!(errors.is_empty(), "{errors:?}");
    let matcher = Matcher::new(&layers).unwrap();
    let table = Arc::new(TagTable::new(vec!["rank".into()], vec![Value::Number(1.)], vec![0, 0]));
    let rows = vec![Properties::tags(table, 0..2); 10_000];
    let mut scan = matcher.scan(&ml_style_vm::Environment::default());
    let (_, bytes) = measure("matcher borrowed fallback", || {
        let found = scan.evaluate_many(black_box(&rows), |p| (p, GeometryType::LineString));
        assert!(found.features(0).is_empty());
    });
    assert!(bytes < rows.len(), "unexpected per-row allocation: {bytes} bytes");
}

#[test]
fn multi_section_scan_reuses_unshared_storage() {
    let expr = compile_expression(
        &json!(["format",["get","a"],{"font-scale":1.5},"\n",["get","b"],{}]),
        &json!({"type":"formatted"}),
        None,
    )
    .unwrap();
    let mut scan = expr.scan();
    let features = ["road", "path"].map(|a| {
        let Value::Object(props) = Value::from_json(&json!({"a":a,"b":"text"})) else { unreachable!() };
        Feature::new(Properties::Object(props))
    });
    let (count, _) = measure("multi-section scan", || {
        for i in 0..10000 {
            black_box(scan.evaluate(&EvalContext::new(&features[i % 2])));
        }
    });
    assert_eq!(count, 0);
}

#[test]
fn extracting_a_palette_does_not_copy_match_labels() {
    let labels: Vec<_> = (0..1024).map(|i| format!("class-{i}")).collect();
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[
        {"id":"lots","type":"fill","source":"s","paint":{
            "fill-color":["match",["get","zone"],labels,"red","blue"]
        }}
    ]}));
    assert!(errors.is_empty(), "{errors:?}");
    let color = layers[0].paint(Paint::FillColor);
    let counts = measure("extract palette, 1024 labels", || {
        let classes = color.color_classification().unwrap();
        assert_eq!(classes.palette().len(), 2);
        black_box(classes);
    });
    assert!(counts.0 <= 1, "{counts:?}");
}

#[test]
fn classifying_nested_rules_does_not_allocate() {
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[
        {"id":"roads","type":"line","source":"s","paint":{
            "line-color":[
                "case",
                ["==", ["get", "bridge"], true],
                ["match", ["get", "class"], ["motorway", "trunk"], "red", "orange"],
                ["match", ["get", "class"], "motorway", "blue", "primary", "green", "gray"]
            ]
        }}
    ]}));
    assert!(errors.is_empty(), "{errors:?}");
    let classes = layers[0].paint(Paint::LineColor).color_classification().unwrap();
    let features = [
        json!({"bridge": true, "class": "motorway"}),
        json!({"bridge": false, "class": "primary"}),
        json!({"class": "other"}),
    ]
    .map(|raw| {
        let Value::Object(props) = Value::from_json(&raw) else { unreachable!() };
        Feature::new(Properties::Object(props))
    });
    let (count, _) = measure("classify nested match/case", || {
        for i in 0..10_000 {
            black_box(classes.classify(&features[i % features.len()]));
        }
    });
    assert_eq!(count, 0);
}

#[test]
fn a_theme_edit_reports_just_the_affected_paint_on_each_layer() {
    use ml_style_vm::style::LayerEditor;
    let layers: Vec<_> = (0..100)
        .map(|i| {
            json!({"id": format!("layer-{i}"),"type":"fill","source":"s","paint":{
                "fill-color":["global-state","color"],"fill-opacity":["global-state","opacity"],
                "fill-outline-color":["global-state","edge"]
            }})
        })
        .collect();
    let mut editor = LayerEditor::new(&json!({"version":8,"layers":layers,"state":{
        "color":{"default":"red"},"opacity":{"default":0.3},"edge":{"default":"white"}
    }}))
    .unwrap();
    let mut opacity = 0.4;
    measure("edit theme, 100 layers", || {
        let changes = editor.set_state_default("opacity", opacity).unwrap();
        assert_eq!(changes.paint_edited().len(), 100);
        for i in 0..100 {
            assert!(changes.changed_paint_properties(i).eq(["fill-opacity"]));
        }
        opacity += 0.1;
    });
}
