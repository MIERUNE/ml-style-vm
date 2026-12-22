use ml_style_vm::style::{CompiledLayers, optimize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[test]
fn optimizer_compatibility_cases() {
    let fixtures: Value = serde_json::from_str(include_str!("compatibility/optimizer.json")).unwrap();
    let fixtures = fixtures.as_object().unwrap();
    assert!(!fixtures.is_empty());
    for (name, fixture) in fixtures {
        let reason = fixture["reason"].as_str().expect("Each case needs a reason");
        let before = fixture.get("before").expect("Missing input style");
        let expected = fixture.get("after").expect("Missing expected style");
        let mut optimized = before.clone();
        optimize(&mut optimized);
        assert_eq!(&optimized, expected, "{name} ({reason})");
        assert_eq!(optimize(&mut optimized), 0, "{name} is not idempotent");

        let compile = |def: &Value| {
            CompiledLayers::compile(def)
                .0
                .into_iter()
                .map(|layer| (layer.id().to_owned(), layer.layout_group_index(), layer.layout_zoom_group_index()))
                .collect::<Vec<_>>()
        };
        let original = compile(before);
        assert_eq!(original, compile(&optimized), "{name} changed layer sharing");
        if let Some(expected) = fixture.get("expected_sharing") {
            let mut by_group = BTreeMap::<usize, Vec<&str>>::new();
            for (id, _, layout_zoom_group_index) in &original {
                by_group.entry(*layout_zoom_group_index).or_default().push(id);
            }
            let actual = json!(by_group.into_values().collect::<Vec<_>>());
            assert_eq!(&actual, expected, "{name} ({reason})");
        }
    }
}

#[test]
fn outline_follows_fill_only_when_absent() {
    use ml_style_vm::style::Paint;
    let style = json!({"layers":[
        {"id":"a","type":"fill","paint":{"fill-color":"red"}},
        {"id":"b","type":"fill","paint":{"fill-outline-color":null}},
        {"id":"c","type":"fill","paint":{"fill-outline-color":"red"}},
        {"id":"d","type":"line"}
    ]});
    let layers = CompiledLayers::compile(&style).0;
    let outline = Paint::FillOutlineColor;
    assert_eq!(layers[0].paint_properties().fallback_key(outline), Some(Paint::FillColor));
    assert_eq!(layers[0].paint_properties().fallback_key(Paint::FillColor), None);
    for layer in layers.iter().skip(1) {
        assert_eq!(layer.paint_properties().fallback_key(outline), None);
    }
}

#[test]
fn explicit_overlap_takes_precedence_over_legacy_flags() {
    use ml_style_vm::{EvalContext, style::Layout};
    let style = json!({"layers":[
        {"id":"a","type":"symbol","layout":{"icon-allow-overlap":true}},
        {"id":"b","type":"symbol","layout":{"icon-allow-overlap":true,"icon-overlap":"never",
            "text-allow-overlap":false,"text-overlap":"cooperative"}},
        {"id":"c","type":"symbol","layout":{"icon-overlap":null,"text-overlap":null,"text-allow-overlap":true}},
        {"id":"d","type":"line"}
    ]});
    let layers = CompiledLayers::compile(&style).0;
    let modes = |i: usize| {
        [Layout::IconOverlap, Layout::TextOverlap]
            .map(|key| layers[i].layout_properties().overlap_mode(key, &EvalContext::default()))
    };
    assert_eq!(modes(0), [Some("always"), Some("never")]);
    assert_eq!(modes(1), [Some("never"), Some("cooperative")]);
    assert_eq!(modes(2), [Some("never"), Some("always")]);
    assert_eq!(modes(3), [None, None]);
    assert_eq!(layers[0].layout_properties().overlap_mode(Layout::IconImage, &EvalContext::default()), None);
}

#[test]
fn layout_groups_match_upstream_group_by_layout() {
    let fixture: Value = serde_json::from_str(include_str!("compatibility/layout-groups.json")).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let style = json!({"layers": case["layers"]});
        let layers = CompiledLayers::compile(&style).0;
        let mut by_group = BTreeMap::<usize, Vec<&str>>::new();
        for layer in &layers {
            by_group.entry(layer.layout_zoom_group_index()).or_default().push(layer.id());
        }
        let actual = json!(by_group.into_values().collect::<Vec<_>>());
        assert_eq!(actual, case["groups"], "{name}");
    }
}

mod expressions {
    use ml_style_vm::{EvalContext, Feature, Object, Properties, Value, compile_expression, compile_filter};
    use serde_json::{Value as Json, json};
    use std::sync::Arc;

    fn evaluate(expr: &Json, ctx: &EvalContext<'_>) -> Value {
        compile_expression(expr, &Json::Null, None).unwrap().try_evaluate(ctx).unwrap()
    }

    // JavaScript Object.prototype names are ordinary data keys, including when set to null.
    #[test]
    fn lookups_distinguish_missing_null_and_explicit_keys() {
        for key in ["__proto__", "constructor", "toString", "hasOwnProperty"] {
            let get = compile_expression(&json!(["get", key]), &Json::Null, None).unwrap();
            let has = compile_expression(&json!(["has", key]), &Json::Null, None).unwrap();
            let state = compile_expression(&json!(["feature-state", key]), &Json::Null, None).unwrap();
            for input in [None, Some(Value::Null), Some(Value::from("road"))] {
                let mut properties = Object::new();
                let mut feature_state = Object::new();
                if let Some(value) = &input {
                    properties.insert(key.into(), value.clone());
                    feature_state.insert(key.into(), Value::from("selected"));
                }
                let feature = Feature::new(Properties::Object(Arc::new(properties)));
                let ctx = EvalContext::default().with_feature_with_state(&feature, &feature_state);
                assert_eq!(has.try_evaluate(&ctx).unwrap().as_bool(), Some(input.is_some()), "{key}");
                assert!(get.try_evaluate(&ctx).unwrap().structural_eq(input.as_ref().unwrap_or(&Value::Null)), "{key}");
                let actual = state.try_evaluate(&ctx).unwrap();
                if input.is_some() {
                    assert_eq!(actual.as_str(), Some("selected"), "{key}");
                } else {
                    assert!(actual.is_null(), "{key}");
                }
            }
        }
    }

    // Legacy filters read the same keys; Style Spec JS 27.6.0 returns true for
    // `["has", "__proto__"]` and false for `["!has", "constructor"]` on any feature.
    #[test]
    fn legacy_filters_treat_prototype_names_as_data() {
        for key in ["__proto__", "constructor", "toString", "hasOwnProperty"] {
            for input in [None, Some(Value::from("road"))] {
                let mut properties = Object::new();
                if let Some(value) = &input {
                    properties.insert(key.into(), value.clone());
                }
                let feature = Feature::new(Properties::Object(Arc::new(properties)));
                let ctx = EvalContext::new(&feature);
                let test = |filter: Json| compile_filter(&filter, None).unwrap().try_evaluate(&ctx).unwrap().as_bool();
                let present = input.is_some();
                assert_eq!(test(json!(["has", key])), Some(present), "has {key}");
                assert_eq!(test(json!(["!has", key])), Some(!present), "!has {key}");
                assert_eq!(test(json!(["==", key, "road"])), Some(present), "== {key}");
                assert_eq!(test(json!(["in", key, "road"])), Some(present), "in {key}");
            }
        }
    }

    #[test]
    fn match_accepts_prototype_names_and_rejects_real_duplicates() {
        let input = json!(["get", "kind"]);
        let expr = json!(["match", input, "__proto__", 1, ["constructor", "toString", "hasOwnProperty"], 2, 0]);
        let compiled = compile_expression(&expr, &Json::Null, None).unwrap();
        for (key, expected) in
            [("__proto__", 1.), ("constructor", 2.), ("toString", 2.), ("hasOwnProperty", 2.), ("other", 0.)]
        {
            let mut props = Object::new();
            props.insert("kind".into(), Value::from(key));
            let feature = Feature::new(Properties::Object(Arc::new(props)));
            let value = compiled.try_evaluate(&EvalContext::new(&feature)).unwrap();
            assert_eq!(value.as_f64(), Some(expected), "{key}");
        }
        let duplicate = json!(["match", input, ["road", "__proto__"], 1, "__proto__", 2, 0]);
        let Err(errors) = compile_expression(&duplicate, &Json::Null, None) else { panic!("duplicate accepted") };
        assert_eq!(errors[0].path, "[4]");
        assert_eq!(errors[0].message, "Branch labels must be unique.");
    }

    #[test]
    fn color_arrays_preserve_straight_channels_and_premultiply_once() {
        for alpha in [0., 0.25, 0.5, 1.] {
            let channels = json!([64, 32, 16, alpha]);
            let mut props = Object::new();
            props.insert("paint".into(), Value::from_json(&channels));
            let feature = Feature::new(Properties::Object(Arc::new(props)));
            let ctx = EvalContext::new(&feature);
            for arg in [json!(["literal", channels]), json!(["get", "paint"])] {
                let expr = json!(["to-color", arg]);
                let value = evaluate(&expr, &ctx);
                let color = value.as_color().unwrap();
                assert_eq!(
                    color.premultiplied_rgba(),
                    [64. / 255. * alpha, 32. / 255. * alpha, 16. / 255. * alpha, alpha]
                );
                let round_trip = evaluate(&json!(["to-rgba", expr]), &ctx);
                assert!(round_trip.structural_eq(&Value::from_json(&channels)), "{arg} at alpha {alpha}");
            }
        }
    }
}

// Style Spec JS 27.6.0 looks up legacy function inputs in plain objects that inherit
// Object.prototype. These names are ordinary labels and feature keys here.
mod legacy_functions {
    use ml_style_vm::{
        EvalContext, Feature, Object, Properties, Value,
        style::{Severity, Style, validate},
    };
    use serde_json::{Value as Json, json};
    use std::sync::Arc;

    const NAMES: [&str; 4] = ["__proto__", "constructor", "toString", "hasOwnProperty"];

    fn style(layer_type: &str, section: &str, name: &str, value: Json) -> Json {
        json!({"version":8,"sources":{"s":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}},
            "layers":[{"id":"l","type":layer_type,"source":"s",section:{name:value}}]})
    }

    fn feature(entries: &[(&str, &str)]) -> Feature {
        let mut properties = Object::new();
        for (key, value) in entries {
            properties.insert((*key).into(), Value::from(*value));
        }
        Feature::new(Properties::Object(Arc::new(properties)))
    }

    // JS validation rejects these labels as duplicates (`value in {}` in validate_function.ts).
    #[test]
    fn categorical_labels_may_use_prototype_names() {
        let stops: Vec<Json> = NAMES.iter().enumerate().map(|(i, name)| json!([name, i + 1])).collect();
        let function = json!({"type":"categorical","property":"kind","stops":stops,"default":9});
        let input = style("circle", "paint", "circle-radius", function);
        let errors = validate(&input).into_iter().filter(|d| d.severity == Severity::Error).collect::<Vec<_>>();
        assert!(errors.is_empty(), "{errors:?}");
        let style = Style::parse(&input).unwrap();
        let radius = style.layers()[0].paint("circle-radius");
        for (i, name) in NAMES.iter().enumerate() {
            let f = feature(&[("kind", name)]);
            assert_eq!(radius.evaluate(&EvalContext::new(&f)).as_f64(), Some(i as f64 + 1.), "{name}");
        }
        let f = feature(&[("kind", "other")]);
        assert_eq!(radius.evaluate(&EvalContext::new(&f)).as_f64(), Some(9.));
    }

    // JS reads an inherited member such as `Object` for an absent `constructor` property.
    #[test]
    fn source_functions_ignore_inherited_names() {
        for key in NAMES {
            let parse = |property: &str| {
                let function = json!({"type":"identity","property":property,"default":"none"});
                Style::parse(style("symbol", "layout", "text-field", function)).unwrap()
            };
            let (named, absent) = (parse(key), parse("__absent__"));
            let empty = feature(&[]);
            let ctx = EvalContext::new(&empty);
            let expected = absent.layers()[0].layout("text-field").evaluate(&ctx);
            assert!(named.layers()[0].layout("text-field").evaluate(&ctx).structural_eq(&expected), "{key}");
            let own = feature(&[(key, "own")]);
            let text = named.layers()[0].layout("text-field").evaluate(&EvalContext::new(&own)).to_js_string();
            assert_eq!(text, "own", "{key}");
        }
    }

    // JS accepts any name found on `spec.values`, including inherited members.
    #[test]
    fn identity_enum_values_exclude_prototype_names() {
        let function = json!({"type":"identity","property":"cap"});
        let style = Style::parse(style("line", "layout", "line-cap", function)).unwrap();
        let cap = style.layers()[0].layout("line-cap");
        for (input, expected) in NAMES.iter().map(|name| (*name, "butt")).chain([("round", "round")]) {
            let f = feature(&[("cap", input)]);
            assert_eq!(cap.evaluate(&EvalContext::new(&f)).as_str(), Some(expected), "{input}");
        }
    }
}
