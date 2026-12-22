use ml_style_vm::{
    Environment, EvalContext, Feature, MAX_BUILT_STRING, Properties, TagTable, TagValue, Value,
    analysis::ExecutionPath,
    compile_expression,
    plan::PropertyPlan,
    style::{Layout, Style},
};
use serde_json::{Value as Json, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

fn object_feature(data: &Json) -> Feature {
    let Value::Object(props) = Value::from_json(data) else { unreachable!() };
    Feature::new(Properties::Object(props))
}

fn tag_feature(data: &Json) -> Feature {
    let Value::Object(props) = Value::from_json(data) else { unreachable!() };
    let mut keys = Vec::with_capacity(props.len());
    let mut values = Vec::with_capacity(props.len());
    let mut tags = Vec::with_capacity(props.len() * 2);
    for (i, (k, v)) in props.iter().enumerate() {
        keys.push(k.clone());
        values.push(v.clone());
        tags.push(i as u32);
        tags.push(i as u32);
    }
    let len = tags.len() as u32;
    Feature::new(Properties::tags(Arc::new(TagTable::new(keys, values, tags)), 0..len))
}

fn formatted_text(v: &Value) -> &str {
    let Value::Formatted(f) = v else { panic!("expected Formatted, got {v:?}") };
    assert_eq!(f.sections.len(), 1);
    &f.sections[0].text
}

#[test]
fn text_field_shapes_compile_to_label_and_preserve_edge_cases() {
    let americana = json!([
        "let",
        "n",
        ["coalesce", ["get", "name_en"], ["get", "name"], ""],
        [
            "join",
            [
                "split",
                ["join", ["split", ["join", ["split", ["to-string", ["var", "n"]], ";"], "\n"], " - "], "\n"],
                "/"
            ],
            "\n"
        ]
    ]);
    let cases = [
        (json!(["coalesce", ["get", "name_en"], ["get", "name"], ""]), true),
        (json!(["coalesce", ["get", "name_en"], ["get", "name"], "Unknown"]), true),
        (json!(["case", ["has", "name"], ["get", "name"], ""]), true),
        (json!(["format", ["coalesce", ["get", "name_en"], ["get", "name"]], {}]), true),
        (americana.clone(), true),
        (json!(["format", ["get", "name"], {"font-scale": 1.2}]), false),
    ];
    for (expr_json, expect_label) in cases {
        let expr = compile_expression(&expr_json, &json!({"type": "formatted"}), None).unwrap();
        assert_eq!(
            expr.explain().execution == ExecutionPath::Compiled,
            expect_label,
            "unexpected execution {:?} for {expr_json}",
            expr.explain().execution
        );
    }

    let expr = compile_expression(&americana, &json!({"type": "formatted"}), None).unwrap();
    for (data, expected) in [
        (json!({}), ""),
        (json!({"name_en": null, "name": null}), ""),
        (json!({"name_en": "Main St", "name": "Ignored"}), "Main St"),
        (json!({"name_en": null, "name": "A;B - C/D"}), "A\nB\nC\nD"),
        (json!({"name": 42}), "42"),
        (json!({"name": false}), "false"),
        (json!({"name": ["a", "b"]}), "[\"a\",\"b\"]"),
    ] {
        for f in [object_feature(&data), tag_feature(&data)] {
            let ctx = EvalContext::new(&f);
            assert_eq!(formatted_text(&expr.try_evaluate(&ctx).unwrap()), expected, "data={data}");
        }
    }

    // Oversized array coercion must still produce the exact MAX_BUILT_STRING error.
    let big = json!({"name": ["x".repeat(MAX_BUILT_STRING - 3)]});
    for f in [object_feature(&big), tag_feature(&big)] {
        let ctx = EvalContext::new(&f);
        assert!(expr.try_evaluate(&ctx).is_err());
    }
}

#[test]
fn section_fields_preserve_missing_null_and_fallbacks_across_object_sizes() {
    let label = compile_expression(
        &json!(["format", ["get", "z"], {"font-scale": 1.5}, "|", ["get", "absent"]]),
        &json!({"type": "formatted"}),
        None,
    )
    .unwrap();
    assert_eq!(label.explain().execution, ExecutionPath::Compiled);
    let mut scan = label.scan();
    for n in [0, 1, 3, 4, 5, 12] {
        for (value, text) in [(json!("山"), "山"), (Json::Null, ""), (json!(7), "7"), (json!(true), "true")] {
            let mut obj = json!({});
            for i in 0..n {
                obj[format!("p{i}")] = json!(i);
            }
            obj["z"] = value;
            for feature in [object_feature(&obj), tag_feature(&obj)] {
                let result = scan.try_evaluate(&EvalContext::new(&feature)).unwrap();
                let Value::Formatted(label) = result else { panic!("formatted label expected") };
                let [first, separator, last] = label.sections.as_slice() else { panic!("expected three runs") };
                assert_eq!((first.text.as_str(), first.scale), (text, Some(1.5)));
                assert_eq!((separator.text.as_str(), last.text.as_str()), ("|", ""));
            }
        }
    }
}

#[test]
fn section_fields_read_the_last_valid_tag_in_the_feature_range() {
    let table = TagTable::from_tags(
        vec!["name".into(), "name".into()],
        vec![
            TagValue::String("old".into()),
            TagValue::Other(Arc::new(Value::from("new"))),
            TagValue::Null,
            TagValue::Number(42.0),
        ],
        vec![0, 0, 1, 1, 0, 99, 99, 0, 0, 2, 0, 3],
    );
    let table = Arc::new(table);
    let label =
        compile_expression(&json!(["format", "[", ["get", "name"], "]"]), &json!({"type": "formatted"}), None).unwrap();
    assert_eq!(label.explain().execution, ExecutionPath::Compiled);
    let mut scan = label.scan();
    for (range, expected) in [(0..2, "[old]"), (0..8, "[new]"), (4..8, "[]"), (0..10, "[]"), (0..12, "[42]")] {
        let feature = Feature::new(Properties::tags(table.clone(), range));
        let result = scan.try_evaluate(&EvalContext::new(&feature)).unwrap();
        assert_eq!(result.to_js_string(), expected);
    }
}

#[test]
fn multi_section_scan_preserves_empty_runs_across_dictionary_changes() {
    let input = json!([
        "format", ["get", "a"], {"font-scale": 1.5}, "\n",
        ["case", ["==", ["get", "a"], ["get", "b"]], "", ["coalesce", ["get", "b"], ""]],
        {"font-scale": 0.75}
    ]);
    let doc = Style::parse_lenient(json!({"version":8, "layers":[
        {"id":"labels", "type":"symbol", "layout":{"text-field":input}}
    ]}));
    let field = doc.layers()[0].layout(Layout::TextField);
    assert_eq!(field.as_expression().unwrap().explain().execution, ExecutionPath::Compiled);
    let plan = PropertyPlan::new([field]);
    let env = Environment::at_zoom(14.);
    let mut scan = plan.scan(&env);
    for (data, expected) in [
        (json!({"a":"山","b":"Mountain"}), "Mountain"),
        (json!({"a":"山","b":"山"}), ""),
        (json!({"a":"山","b":"Hill"}), "Hill"),
    ] {
        let feature = tag_feature(&data);
        for _ in 0..2 {
            let Value::Formatted(label) = &scan.evaluate(&feature)[0] else { panic!("expected formatted text") };
            let [first, separator, last] = label.sections.as_slice() else { panic!("expected three sections") };
            assert_eq!((first.text.as_str(), first.scale), ("山", Some(1.5)));
            assert_eq!((separator.text.as_str(), separator.scale), ("\n", None));
            assert_eq!((last.text.as_str(), last.scale), (expected, Some(0.75)));
        }
    }
}

#[test]
fn property_plan_caches_formatted_text_fields_and_invalidates_on_dictionary_change() {
    let doc = Style::parse_lenient(json!({
        "version": 8,
        "layers": [
            {
                "id": "road_label",
                "type": "symbol",
                "layout": {
                    "text-field": ["coalesce", ["get", "name_en"], ["get", "name"], ""]
                }
            },
            {
                "id": "poi_label",
                "type": "symbol",
                "layout": {
                    "text-field": ["get", "name"]
                }
            },
            {
                "id": "camera_label",
                "type": "symbol",
                "layout": {
                    "text-field": ["step", ["zoom"], "low", 10, "high"]
                }
            }
        ]
    }));
    let road_plan = doc.layers()[0].try_property_plan([Layout::TextField]).unwrap();
    let poi_plan = doc.layers()[1].try_property_plan([Layout::TextField]).unwrap();
    let camera_plan = doc.layers()[2].try_property_plan([Layout::TextField]).unwrap();

    let table = |en: &str, local: &str| {
        Arc::new(TagTable::new(
            vec!["name_en".into(), "name".into()],
            vec![en.into(), local.into()],
            vec![0, 0, 1, 1, 1, 1],
        ))
    };
    let env = Environment::at_zoom(12.);
    let mut road_scan = road_plan.scan(&env);
    let mut poi_scan = poi_plan.scan(&env);
    let mut camera_scan = camera_plan.scan(&env);

    for (en, local) in [("Broadway", "ブロードウェイ"), ("Market St", "マーケット通り"), ("Broadway", "ブロードウェイ")]
    {
        let dict = table(en, local);
        let both = Feature::new(Properties::tags(dict.clone(), 0..4));
        let local_only = Feature::new(Properties::tags(dict.clone(), 4..6));
        let empty = Feature::new(Properties::tags(dict, 0..0));
        for _ in 0..4 {
            assert_eq!(formatted_text(&road_scan.evaluate(&both)[0]), en);
            assert_eq!(formatted_text(&road_scan.evaluate(&local_only)[0]), local);
            assert_eq!(formatted_text(&road_scan.evaluate(&empty)[0]), "");
            assert_eq!(formatted_text(&poi_scan.evaluate(&both)[0]), local);
            assert_eq!(formatted_text(&poi_scan.evaluate(&empty)[0]), "");
            assert_eq!(formatted_text(&camera_scan.evaluate(&both)[0]), "high");
        }
    }
    let low_env = Environment::at_zoom(8.);
    let mut low_camera = camera_plan.scan(&low_env);
    assert_eq!(formatted_text(&low_camera.evaluate(None)[0]), "low");
}

#[test]
fn property_plan_does_not_cache_host_callback_text_fields() {
    let doc = Style::parse_lenient(json!({
        "version": 8,
        "layers": [
            {
                "id": "script_check",
                "type": "symbol",
                "layout": {
                    "text-field": ["case", ["is-supported-script", ["get", "name"]], ["get", "name"], "fallback"]
                }
            }
        ]
    }));
    let calls = AtomicUsize::new(0);
    let checker = |_: &str| {
        calls.fetch_add(1, Ordering::Relaxed);
        true
    };
    let env = Environment::at_zoom(12.).with_supported_script(&checker);
    let plan =
        PropertyPlan::new([doc.layers()[0].layout(Layout::TextField), doc.layers()[0].layout(Layout::TextField)]);
    let mut scan = plan.scan(&env);
    let table = Arc::new(TagTable::new(vec!["name".into()], vec!["Tokyo".into()], vec![0, 0]));
    let f = Feature::new(Properties::tags(table, 0..2));
    for _ in 0..3 {
        let row = scan.evaluate(&f);
        assert_eq!(formatted_text(&row[0]), "Tokyo");
        assert_eq!(formatted_text(&row[1]), "Tokyo");
    }
    // Two outputs * 3 evaluations = 6 host callback invocations (never deduped or memoized).
    assert_eq!(calls.load(Ordering::Relaxed), 6);
}

#[test]
fn section_scans_preserve_retained_labels_and_recover_after_fallback() {
    let input = json!(["format", ["get", "a"], {"font-scale":1.5}, "\n",
        ["case", ["==", ["get", "a"], ["get", "b"]], "", ["coalesce", ["get", "b"], ""]],
        {"font-scale":0.75}]);
    let style = Style::parse_lenient(json!({"version":8, "layers":[
        {"id":"labels","type":"symbol","layout":{"text-field":input}}
    ]}));
    let field = style.layers()[0].layout(Layout::TextField);
    let expr = field.as_expression().unwrap();
    let plan = PropertyPlan::new([field]);
    let env = Environment::at_zoom(14.);
    let mut rows = plan.scan(&env);
    let mut scan = expr.scan();
    let mut held = Vec::new();
    for (i, data) in [
        json!({"a":"山","b":"Mountain"}),
        json!({"a":"A","b":"A"}),
        json!({"a":"x".repeat(20000),"b":"B"}),
        json!({"b":"B"}),
        json!({"a":"X","b":12}),
        json!({"a":null,"b":""}),
        json!({"a":"end","b":"last"}),
    ]
    .into_iter()
    .enumerate()
    {
        for feature in [object_feature(&data), tag_feature(&data)] {
            let ctx = EvalContext::at_zoom(14.).with_feature(&feature);
            let expected = expr.evaluate(&ctx);
            let actual = scan.evaluate(&ctx);
            let row = &rows.evaluate(&feature)[0];
            assert!(actual.structural_eq(&expected));
            assert!(row.structural_eq(&expected));
            if i == 0 {
                held.push((actual, row.clone(), expected));
            }
        }
    }
    for (actual, row, expected) in held {
        assert!(actual.structural_eq(&expected));
        assert!(row.structural_eq(&expected));
    }
}
