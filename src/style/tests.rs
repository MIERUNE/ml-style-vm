use super::programs::{Syntax, compile_non_expression};
use super::*;
use crate::{EvalContext, Properties, Spec};
use serde_json::json;

// The layout and paint sections of the bundled reference for the layer types the crate compiles.
fn spec() -> &'static J {
    use std::sync::OnceLock;
    static SPEC: OnceLock<J> = OnceLock::new();
    SPEC.get_or_init(|| {
        let mut reference = include_str!("../../reference/v8.json").parse::<J>().expect("reference/v8.json");
        // In the order of scripts/gen-property-keys.ts, which assigns the layer type indices.
        let mut types: Vec<_> = reference["layer"]["type"]["values"].as_object().unwrap().keys().cloned().collect();
        types.sort_by_key(|ty| LayerType::parse(ty).index().expect("missing layer type"));
        let sections = types.iter().flat_map(|ty| ["layout", "paint"].map(|kind| format!("{kind}_{ty}")));
        J::Object(sections.map(|section| (section.clone(), reference[&section].take())).collect())
    })
}

#[test]
fn generated_name_lookup_maps_back_to_property_slots() {
    fn verify<K: Key>(keys: &[K]) {
        for &key in keys {
            assert_eq!(K::from_name(key.name()), Some(key));
            assert_eq!(K::from_name(&format!("{}-unknown", key.name())), None);
            // The second byte is not sampled, so this hits the same hash slot.
            let mut collision = key.name().to_string();
            collision.replace_range(1..2, "?");
            assert_eq!(K::from_name(&collision), None);
        }
        for name in ["", "x", "line-💡", "線の太さ", "LINE-WIDTH"] {
            assert_eq!(K::from_name(name), None);
        }
    }
    verify(&Layout::ALL);
    verify(&Paint::ALL);
}

#[test]
fn layer_diagnostics_report_filters_and_properties_before_fallback() {
    let style = json!({"version": 8, "layers": [
        {"id": "background", "type": "background", "paint": {"background-color": "red"}},
        {"id": "road", "type": "line", "filter": ["==", ["get", "class"]],
         "paint": {"fill-color": "red", "line-width": ["+", 1, "bad"], "line-opacity": 0.5}}
    ]});
    let compiler = LayerCompiler::new(&style);
    let diagnostics = compiler.layer_diagnostics();
    assert_eq!(diagnostics.len(), 3);
    assert!(diagnostics.iter().all(|d| d.severity == Severity::Error && d.code == DiagnosticCode::Compilation));
    assert_eq!(diagnostics[0].path, "layers[1].filter");
    assert_eq!(diagnostics[1].path, r#"layers[1].paint["fill-color"]"#);
    assert_eq!(diagnostics[2].path, r#"layers[1].paint["line-width"][2]"#);
    assert!(compiler.compile()[1].data.filter.is_none());
}

#[test]
fn optimize_repeated_paint_respects_property_types_and_signed_zero() {
    let mut style = json!({"layers":[
        {"id":"a","type":"line","paint":{"line-width":["+",1,2],"line-offset":["*",0.0,1]}},
        {"id":"b","ref":"a","paint":{"line-width":["+",1,2],"line-offset":["*",-0.0,1]}},
        {"type":"fill","paint":{"fill-antialias":["+",1,2]}}
    ]});
    assert_eq!(optimize(&mut style), 4);
    for (i, zero) in [0.0f64, -0.0].into_iter().enumerate() {
        let paint = &style["layers"][i]["paint"];
        assert_eq!(paint["line-width"], json!(["literal", 3.0]));
        assert_eq!(paint["line-offset"][1].as_f64().unwrap().to_bits(), zero.to_bits());
    }
    assert_eq!(style["layers"][2]["paint"]["fill-antialias"], json!(["+", 1, 2]));
    assert_eq!(optimize(&mut style), 0);
}

#[test]
fn optimize_keeps_nonconstant_inputs_errors_and_layer_groups() {
    let before = json!({"version": 8, "metadata": {"custom": true}, "layers": [
        {"id": "a", "type": "line", "source": "v", "filter": ["==", 1, 1],
         "layout": {"line-cap": "round"},
         "paint": {"line-width": ["*", -1, 0], "line-opacity": ["number", ["get", "opacity"]]}},
        {"id": "b", "ref": "a", "paint": {"line-width": ["+", 1, 2], "line-offset": ["+", 1, "bad"]}},
        {"id": "c", "type": "fill", "paint": {"fill-antialias": ["<", 2, 1], "fill-color": ["to-color", "red"]}}
    ]});
    let mut after = before.clone();
    assert_eq!(optimize(&mut after), 3);
    assert_eq!(optimize(&mut after), 0);
    let after: J = serde_json::from_str(&after.to_string()).unwrap();
    assert_eq!(after["metadata"], before["metadata"]);
    for (index, key) in [(0, "filter"), (0, "layout"), (1, "ref")] {
        assert_eq!(after["layers"][index][key], before["layers"][index][key]);
    }
    for (index, key) in [(0, "line-opacity"), (1, "line-offset"), (2, "fill-color")] {
        assert_eq!(after["layers"][index]["paint"][key], before["layers"][index]["paint"][key]);
    }
    let old = LayerCompiler::new(&before);
    let new = LayerCompiler::new(&after);
    assert_eq!(old.layer_diagnostics(), new.layer_diagnostics());
    for (a, b) in old.compile().iter().zip(new.compile()) {
        assert_eq!(
            (a.layout_group_index, a.layout_zoom_group_index),
            (b.layout_group_index, b.layout_zoom_group_index)
        );
        for (name, _) in a.data.paint.declarations() {
            let a = a.data.paint[name].evaluate(&crate::EvalContext::at_zoom(10.0));
            let b = b.data.paint[name].evaluate(&crate::EvalContext::at_zoom(10.0));
            if let (Value::Number(a), Value::Number(b)) = (&a, &b) {
                assert_eq!(a.to_bits(), b.to_bits());
            } else {
                assert_eq!(a.to_json(), b.to_json());
            }
        }
    }
}

#[test]
fn compiled_programs_share_only_scalar_state() {
    for (default, shared) in [(json!(3), true), (json!([3]), false)] {
        let style = json!({"version": 8, "state": {"x": {"default": default}}, "layers": [
            {"id": "a", "type": "line", "filter": ["==", ["global-state", "x"], 3],
             "paint": {"line-width": ["number", ["global-state", "x"], 5]}}
        ]});
        let compiler = LayerCompiler::new(&style);
        let layers = compiler.compile();
        let layer = &layers[0];
        let width = layer.data.paint[Paint::LineWidth].as_expression().unwrap();
        let filter = layer.data.filter.as_ref().unwrap();
        assert_eq!(
            Arc::ptr_eq(width.dynamic_defaults.as_ref().unwrap(), filter.dynamic_defaults.as_ref().unwrap()),
            shared
        );
    }
}

#[test]
fn diagnostics_come_from_the_compilation_they_describe() {
    let style = json!({"version": 8, "layers": [
        {"id": "untyped", "filter": ["==", ["get", "class"]]},
        {"id": "road", "type": "line", "layout": {"line-cap": null, "line-join": "round"},
         "paint": {"line-color": "not a color", "line-width": null, "line-opacity": ["get"]}}
    ]});
    let compiler = LayerCompiler::new(&style);
    let (layers, diagnostics) = compiler.compile_with_diagnostics();
    // The untyped layer is skipped, so its filter is not compiled or reported.
    let found: Vec<_> = diagnostics.iter().map(|d| d.path.as_str()).collect();
    assert_eq!(found, ["layers[0].type", r#"layers[1].paint["line-color"]"#, r#"layers[1].paint["line-opacity"]"#]);
    assert_eq!(compiler.layer_diagnostics(), diagnostics);
    let compiled = compiler.compile();
    assert_eq!(layers.len(), 1);
    assert_eq!(compiled.len(), 1);
    // The reported values compile to their defaults. `null` is not reported.
    let road = &layers[0];
    let paint = |key| road.paint(key).evaluate(&crate::EvalContext::at_zoom(0.));
    let default = Layer::with_defaults("", LayerType::Line, "");
    let default_paint = |key| default.paint(key).evaluate(&crate::EvalContext::at_zoom(0.));
    for key in [Paint::LineColor, Paint::LineOpacity] {
        assert_eq!(paint(key).to_json(), default_paint(key).to_json());
    }
}

#[test]
fn diagnostics_follow_a_custom_property_table() {
    let style = json!({"version": 8, "layers": [
        {"id": "l", "type": "line", "paint": {"line-blur": 1, "line-width": ["+", 1, "x"]}}
    ]});
    let spec = json!({"paint_line": {"line-width": {"type": "number", "default": 1,
        "property-type": "data-driven", "expression": {"interpolated": true, "parameters": ["zoom", "feature"]}}}});
    let compiler = LayerCompiler::with_spec(&style, &spec);
    let paths: Vec<_> = compiler.layer_diagnostics().into_iter().map(|d| d.path).collect();
    assert_eq!(paths, [r#"layers[0].paint["line-blur"]"#, r#"layers[0].paint["line-width"][2]"#]);
    // A layer type missing from the table is not compiled, so not reported.
    let style = json!({"version": 8, "layers": [{"type": "fill", "paint": {"fill-color": ["get"]}}]});
    assert!(LayerCompiler::with_spec(&style, &spec).layer_diagnostics().is_empty());
}

#[test]
fn optimize_combines_scalar_match_arms_without_removing_explicit_values() {
    let before = json!({"version": 8, "layers": [
        {"id": "road", "type": "line", "source": "roads",
         "paint": {
             "line-color": ["match", ["get", "class"], "primary", "#123456",
                            ["secondary", "tertiary"], "#123456", "path", "red", "black"],
             "line-width": ["match", ["get", "class"], "path", 1, "path", 1, 2],
             "line-offset": ["match", ["get", "class"], "path", -0.0, "primary", 0.0, 1],
             "line-opacity": 1
         }},
        {"id": "labels", "type": "symbol", "source": "roads",
         "layout": {"icon-offset": [0, 0]}}
    ]});
    let mut after = before.clone();
    assert_eq!(optimize(&mut after), 1);
    assert_eq!(optimize(&mut after), 0);
    let paint = &after["layers"][0]["paint"];
    assert_eq!(
        paint["line-color"],
        json!(["match", ["get", "class"], ["primary", "secondary", "tertiary"], "#123456", "path", "red", "black"])
    );
    for key in ["line-width", "line-offset", "line-opacity"] {
        assert_eq!(paint[key], before["layers"][0]["paint"][key]);
    }
    assert_eq!(after["layers"][1]["layout"]["icon-offset"], json!([0, 0]));
    let old = LayerCompiler::new(&before);
    let new = LayerCompiler::new(&after);
    assert_eq!(old.layer_diagnostics(), new.layer_diagnostics());
    let a = old.compile();
    let b = new.compile();
    for properties in [
        json!({"class": "primary"}),
        json!({"class": "secondary"}),
        json!({"class": "tertiary"}),
        json!({"class": "path"}),
        json!({"class": "other"}),
        json!({"class": 1}),
        json!({}),
    ] {
        let Value::Object(props) = Value::from_json(&properties) else { unreachable!() };
        let feature = crate::Feature { properties: Properties::Object(props), ..Default::default() };
        let eval = |layers: &[Layer]| {
            layers[0].data.paint[Paint::LineColor]
                .evaluate(&crate::EvalContext::at_zoom(10.0).with_feature(&feature))
                .to_json()
        };
        assert_eq!(eval(&a), eval(&b));
    }
    assert!(b[1].data.layout.is_set(Layout::IconOffset));
}

fn layers(layers: J) -> CompiledLayers {
    LayerCompiler::new(&json!({"version": 8, "layers": layers})).compile()
}

#[test]
fn null_uses_defaults_without_erasing_the_declaration() {
    let style = json!({"version":8, "layers":[
        {"id":"a","type":"line","paint":{"line-width":null,"line-color":null},"layout":{"line-cap":null}},
        {"id":"b","type":"line"}
    ]});
    let compiler = LayerCompiler::new(&style);
    let (layers, diagnostics) = compiler.compile_with_diagnostics();
    assert!(diagnostics.is_empty());
    let eval = |p: &PropertyValue| p.evaluate(&crate::EvalContext::at_zoom(0.)).to_json();
    for key in [Paint::LineWidth, Paint::LineColor] {
        assert_eq!(layers[0].data.paint.declared(key), Some(Declared::Null));
        assert_eq!(layers[1].data.paint.declared(key), None);
        let default = eval(layers[1].paint(key));
        assert!(!default.is_null());
        assert_eq!(eval(layers[0].paint(key)), default);
    }
    assert_eq!(layers[0].data.layout.declared("line-cap"), Some(Declared::Null));
    assert_eq!(eval(layers[0].layout("line-cap")), json!("butt"));
}

#[test]
fn structured_constants_match_literal_expressions() {
    for (ty, values) in [
        ("padding", json!([1, [1, 2, 3], [], [1, "bad"]])),
        ("numberArray", json!([1, [], [1, 2], [1, "bad"]])),
        ("colorArray", json!(["red", [], ["red", "blue"], ["bad"]])),
        ("variableAnchorOffsetCollection", json!([[], ["top", [1, 2]], ["bad", [1, 2]]])),
    ] {
        let declaration = json!({"type":ty});
        let spec = Spec::from_json(&declaration);
        for value in values.as_array().unwrap() {
            let expected = crate::compile_with_spec(&json!(["literal", value]), &spec, None, true)
                .ok()
                .map(|e| e.evaluate(&EvalContext::default()).to_json());
            let actual =
                compile_non_expression(value, &spec).map(|p| p.evaluate(&crate::EvalContext::at_zoom(0.)).to_json());
            assert_eq!(actual, expected, "{ty} {value}");
        }
    }
}

#[test]
fn declared_tells_omitted_null_and_default_values_apart() {
    let l = &layers(json!([{"id": "l", "type": "line", "paint": {
        "line-opacity": 1, "line-blur": null, "line-width": ["get", "w"], "line-foo": 1
    }}]))[0];
    assert_eq!(l.data.paint.declared("line-opacity"), Some(Declared::Value));
    assert_eq!(l.data.paint.declared("line-blur"), Some(Declared::Null));
    assert_eq!(l.data.paint.declared("line-width"), Some(Declared::Expression));
    assert_eq!(l.data.paint.declared("line-color"), None);
    // A line cannot declare a key outside its supported property set.
    assert_eq!(l.data.paint.declared("line-foo"), None);
    assert!(l.data.paint.get("line-foo").is_none());
    assert!(
        l.data.paint.is_set("line-opacity") && !l.data.paint.is_set("line-blur") && !l.data.paint.is_set("line-color")
    );
    let mut names: Vec<_> = l.data.paint.declarations().map(|(name, _)| name).collect();
    names.sort();
    assert_eq!(names, ["line-blur", "line-opacity", "line-width"]);
}

#[test]
fn tokens_resolve_in_values_that_are_neither_expressions_nor_data_driven() {
    let l = &layers(json!([{"id": "l", "type": "symbol", "layout": {
        "text-field": "{name}", "icon-image": ["literal", "{name}"]
    }}]))[0];
    assert!(l.data.layout.resolves_tokens("text-field"));
    assert!(l.data.layout.resolves_tokens(Layout::TextField));
    assert!(!l.data.layout.resolves_tokens("unknown"));
    assert!(!l.data.layout.resolves_tokens(Layout::Visibility));
    assert!(!l.data.paint.resolves_tokens(Paint::TextColor));
    assert!(!l.data.paint.resolves_tokens("icon-image"));
    assert!(!l.data.layout.resolves_tokens("icon-image"));
    let l = &layers(json!([{"id": "l", "type": "symbol", "layout": {
        "text-field": {"type": "identity", "property": "name"}
    }}]))[0];
    assert!(!l.data.layout.resolves_tokens("text-field"));
    assert!(l.data.layout.resolves_tokens("icon-image"));
}

#[test]
fn token_lookup_respects_custom_layer_properties() {
    let input = json!({"layers":[{"type":"custom", "layout":{"text-field":"{label}"}}]});
    let spec = json!({"layout_custom":{"text-field":{"type":"string"}}});
    let layers = LayerCompiler::with_spec(&input, &spec).compile();
    let layout = layers[0].layout_properties();
    assert!(layout.resolves_tokens("text-field"));
    assert!(!layout.resolves_tokens("icon-image"));
}

#[test]
fn tokens_are_replaced_with_feature_properties() {
    let Value::Object(o) = Value::from_json(&json!({"name": "A", "n": 1.5, "b": true})) else { unreachable!() };
    let props = Properties::Object(o);
    assert_eq!(resolve_tokens(&props, "{name}-{n}/{b}{missing}"), "A-1.5/true");
    assert_eq!(resolve_tokens(&props, "{} {{name}} {name"), "{} {A} {name");
    assert_eq!(resolve_tokens(&props, "{name}"), "A");
    assert_eq!(resolve_tokens(&props, "{n}"), "1.5");
    assert_eq!(resolve_tokens(&props, "{missing}"), "");
    assert_eq!(resolve_tokens(&props, "地名{name}駅{b}"), "地名A駅true");
    assert_eq!(resolve_tokens(&props, "地名{}"), "地名{}");
}

#[test]
fn compiled_layers_outlive_borrowed_style_and_spec() {
    let results = {
        let style = json!({"layers":[
            {"id":"child","ref":"p","source":"child","source-layer":"roads","minzoom":3,
             "filter":["has","x"],"paint":{"line-width":["+",1,2]}},
            {"id":"p","type":"fill"},
            {"id":"p","type":"line","source":"parent","filter":null,"maxzoom":12}
        ]});
        let reference = spec().clone();
        let compiled = LayerCompiler::new(&style).compile();
        let with_spec = LayerCompiler::with_spec(&style, &reference).compile();
        [compiled, with_spec, Style::parse_lenient(style).layers]
    };
    for layers in results {
        let child = &layers[0];
        assert_eq!(child.data.id, "child");
        assert_eq!(child.data.source.as_deref(), Some("parent"));
        assert_eq!(child.data.source_layer.as_deref(), Some("roads"));
        assert_eq!((child.data.min_zoom, child.data.max_zoom), (3., 12.));
        assert!(child.data.filter.is_none());
        assert_eq!(child.paint("line-width").evaluate(&crate::EvalContext::at_zoom(0.)).as_f64(), Some(3.));
    }
}

#[test]
fn refs_use_only_direct_parents_in_compilation_and_optimization() {
    let mut style = json!({"layers":[
        {"id":"a","type":"line","ref":"b","paint":{"fill-opacity":["+",0.25,0.25]}},
        {"id":"b","type":"fill","ref":"a","paint":{"line-width":["+",2,3]}},
        {"id":"c","ref":"missing","type":"line","paint":{"line-width":["+",1,2]}},
        {"id":"d","ref":"d","type":"fill"}
    ]});
    assert_eq!(optimize(&mut style), 3);
    assert_eq!(optimize(&mut style), 0);
    let layers = LayerCompiler::new(&style).compile();
    assert_eq!(layers.iter().map(|l| l.data.ty.name()).collect::<Vec<_>>(), ["fill", "line", "line", "fill"]);
}

#[test]
fn lenient_forward_ref_uses_the_last_duplicate_id() {
    let ls = layers(json!([
        {"id":"child", "ref":"parent"},
        {"id":"parent", "type":"fill", "source":"first"},
        {"id":"parent", "type":"line", "source":"last"}
    ]));
    assert_eq!(ls[0].layer_type(), &LayerType::Line);
    assert_eq!(ls[0].data.source.as_deref(), Some("last"));
}

#[test]
fn zoom_groups_keep_json_equality_for_signed_zero_and_invalid_bounds() {
    let ls = layers(json!([
        {"id":"a", "type":"background", "minzoom":-0.0},
        {"id":"b", "type":"background", "minzoom":0.0},
        {"id":"c", "type":"background", "minzoom":0},
        {"id":"d", "type":"background", "maxzoom":{"x":1,"y":2}},
        {"id":"e", "type":"background", "maxzoom":{"y":2,"x":1}},
        {"id":"f", "type":"background"}
    ]));
    let groups: Vec<_> = ls.iter().map(Layer::layout_zoom_group_index).collect();
    assert_eq!(groups, [0, 0, 2, 3, 3, 5]);
}

#[test]
fn ref_layers_take_the_layout_their_parent_declares() {
    let ls = layers(json!([
        {"id": "a", "type": "symbol", "source": "s", "minzoom": 3,
            "layout": {"text-field": ["concat", "{x}", ""], "text-overlap": "always"}},
        {"id": "b", "ref": "a", "paint": {"text-color": "red"}},
        {"id": "c", "type": "symbol", "source": "s", "layout": {"text-field": ["concat", "{x}", ""], "text-overlap": "always"}}
    ]));
    let (a, b, c) = (&ls[0], &ls[1], &ls[2]);
    assert_eq!((&b.data.ty, b.data.source.as_deref(), b.data.min_zoom), (&LayerType::Symbol, Some("s"), 3.0));
    assert!(b.data.layout.is_set("text-overlap") && !b.data.layout.resolves_tokens("text-field"));
    assert!(b.data.paint.is_set("text-color") && !a.data.paint.is_set("text-color"));
    assert_eq!((a.layout_group_index, b.layout_group_index, c.layout_group_index), (0, 0, 0));
    assert_eq!((a.layout_zoom_group_index, b.layout_zoom_group_index, c.layout_zoom_group_index), (0, 0, 2));
}

#[test]
fn sharing_keys_compare_definitions_as_written() {
    let ls = layers(json!([
        {"id": "a", "type": "line", "source": "s", "source-layer": "roads", "filter": ["==", "k", 1]},
        {"id": "sourceless", "type": "line"},
        {"id": "no-type"},
        {"id": "b", "type": "line", "source": "s", "source-layer": "roads", "filter": ["==", "k", 1], "maxzoom": 9},
        {"id": "c", "type": "line", "source": "s", "source-layer": "roads", "filter": ["==", "k", 2]},
        {"id": "d", "type": "line", "source": "s", "source-layer": "roads", "filter": ["==", "k", 1], "layout": null}
    ]));
    let ids: Vec<_> = ls.iter().map(|l| l.data.id.as_str()).collect();
    assert_eq!(ids, ["a", "sourceless", "b", "c", "d"]);
    let keys: Vec<_> = ls.iter().map(|l| (l.layout_group_index, l.layout_zoom_group_index)).collect();
    assert_eq!(keys, [(0, 0), (1, 1), (0, 2), (3, 3), (4, 4)]);
}

#[test]
fn programs_are_shared_within_one_compilation_and_declaration() {
    fn expr(v: &PropertyValue) -> &Expression {
        v.as_expression().unwrap()
    }
    let road = json!({
        "id":"road", "type":"line", "filter":["==", ["get", "class"], "road"],
        "paint":{"line-width":["get", "n"], "line-gap-width":["get", "n"]}
    });
    let mut other = road.clone();
    other["id"] = json!("other");
    let style = json!({"layers":[road, other, {"type":"heatmap"}, {"type":"heatmap"}]});
    let compiler = LayerCompiler::new(&style);
    let ls = compiler.compile();
    let width = expr(ls[0].paint(Paint::LineWidth));
    assert!(std::ptr::eq(width, expr(ls[1].paint(Paint::LineWidth))));
    assert!(Arc::ptr_eq(ls[0].data.filter.as_ref().unwrap(), ls[1].data.filter.as_ref().unwrap()));
    assert!(std::ptr::eq(expr(ls[2].paint("heatmap-color")), expr(ls[3].paint("heatmap-color"))));
    let gap = expr(ls[0].paint(Paint::LineGapWidth));
    assert!(!std::ptr::eq(width, gap));
    let feature = crate::Feature::default();
    let ctx = EvalContext::new(&feature);
    assert_eq!(width.evaluate(&ctx).as_f64(), Some(1.));
    assert_eq!(gap.evaluate(&ctx).as_f64(), Some(0.));
    assert!(!std::ptr::eq(width, expr(compiler.compile()[0].paint(Paint::LineWidth))));

    let custom = LayerCompiler::with_spec(&style, spec()).compile();
    assert!(std::ptr::eq(expr(custom[0].paint(Paint::LineWidth)), expr(custom[1].paint(Paint::LineWidth))));
    assert!(!std::ptr::eq(expr(custom[0].paint(Paint::LineWidth)), expr(custom[0].paint(Paint::LineGapWidth))));
}

#[test]
fn array_defaults_keep_their_layer_identity() {
    let ls = layers(json!([{"type": "symbol"}, {"type": "symbol"}]));
    let font = |layer: &Layer| layer.layout(Layout::TextFont).evaluate(&crate::EvalContext::at_zoom(0.));
    let first = font(&ls[0]);
    let second = font(&ls[1]);
    assert!(matches!(first, Value::Array(_)));
    assert_eq!(first.to_json(), second.to_json());
    assert!(!first.strict_eq(&second));
}

#[test]
fn sharing_preserves_literal_order_and_signed_zero() {
    let pos = json!(["literal", {"a":0.0, "b":1}]);
    let neg = json!(["literal", {"a":-0.0, "b":1}]);
    let reordered = json!(["literal", {"b":1, "a":0.0}]);
    assert!(Syntax(&pos) != Syntax(&neg));
    assert!(Syntax(&pos) != Syntax(&reordered));
    let ls = layers(json!([
        {"type":"line","paint":{"line-offset":["number",["get","x"],0.0]}},
        {"type":"line","paint":{"line-offset":["number",["get","x"],-0.0]}}
    ]));
    for (layer, expected) in ls.iter().zip([0.0f64, -0.0]) {
        let n = layer
            .paint(Paint::LineOffset)
            .evaluate(&crate::EvalContext::at_zoom(0.).with_feature(&crate::Feature::default()));
        assert_eq!(n.as_f64().unwrap().to_bits(), expected.to_bits());
    }
}

#[test]
fn layout_groups_preserve_observable_expression_syntax() {
    let ab = json!(["to-string", ["literal", {"a":1,"b":2}]]);
    let ba = json!(["to-string", ["literal", {"b":2,"a":1}]]);
    let filters = layers(json!([
        {"type":"line","filter":[">",["/",1,0.0],0]},
        {"type":"line","filter":[">",["/",1,-0.0],0]},
        {"type":"line","filter":["==",ab,r#"{"a":1,"b":2}"#]},
        {"type":"line","filter":["==",ba,r#"{"a":1,"b":2}"#]}
    ]));
    let feature = crate::Feature::default();
    let ctx = EvalContext::new(&feature);
    for (i, layer) in filters.iter().enumerate() {
        assert_eq!(layer.filter().unwrap().try_evaluate(&ctx).unwrap().is_truthy(), i % 2 == 0);
        assert_eq!((layer.layout_group_index(), layer.layout_zoom_group_index()), (i, i));
    }

    let symbols = layers(json!([
        {"type":"symbol","layout":{"icon-image":ab,"icon-size":2}},
        {"type":"symbol","layout":{"icon-size":2,"icon-image":ab}},
        {"type":"symbol","layout":{"icon-size":2,"icon-image":ba}}
    ]));
    let groups: Vec<_> = symbols.iter().map(|l| (l.layout_group_index(), l.layout_zoom_group_index())).collect();
    assert_eq!(groups, [(0, 0), (0, 0), (2, 2)]);
}

#[test]
fn indexed_groups_preserve_first_match_and_json_equality() {
    let mut definitions = vec![json!({"id": "child", "ref": "later"}), json!({"id": "skipped"})];
    for i in 0..100 {
        let mut layer = json!({
            "id": i.to_string(), "type": "line", "source": "s",
            "layout": {"line-cap": "round", "line-join": "bevel"},
            "filter": ["==", ["get", "class"], i % 7],
            "paint": {"line-width": i}
        });
        if i % 2 == 1 {
            layer["layout"] = json!({"line-join": "bevel", "line-cap": "round"});
        }
        match i % 3 {
            0 => layer["minzoom"] = json!(2),
            1 => layer["maxzoom"] = J::Null,
            _ => {}
        }
        definitions.push(layer);
    }
    let mut parent = definitions[2].clone();
    parent["id"] = json!("later");
    definitions.push(parent);
    // Only the first layer is a ref. Use its parent as the independent grouping oracle.
    let resolved = std::iter::once(definitions.last().unwrap()).chain(&definitions[1..]);
    const REF_PROPERTIES: [&str; 7] = ["type", "source", "source-layer", "minzoom", "maxzoom", "filter", "layout"];
    let typed: Vec<_> = resolved.filter(|l| l["type"].is_string()).collect();
    let style = json!({"layers": definitions});
    let borrowed = LayerCompiler::new(&style).compile();
    for compiled in [borrowed, Style::parse_lenient(style).layers] {
        assert_eq!(compiled.len(), typed.len());
        for (i, layer) in compiled.iter().enumerate() {
            let first =
                |keys: &[&str]| typed.iter().position(|d| keys.iter().all(|&k| d.get(k) == typed[i].get(k))).unwrap();
            assert_eq!(layer.layout_group_index, first(&["type", "source", "source-layer", "filter", "layout"]));
            assert_eq!(layer.layout_zoom_group_index, first(&REF_PROPERTIES));
        }
    }
}

#[test]
fn geometry_is_needed_for_within_and_distance_anywhere_they_are_evaluated() {
    let poly = json!({"type": "Polygon", "coordinates": [[[0, 0], [1, 0], [1, 1], [0, 0]]]});
    let point = json!({"type": "Point", "coordinates": [0, 0]});
    let needs = |layer: J| layers(json!([layer]))[0].data.needs_geometry;
    assert!(needs(json!({"id": "f", "type": "fill", "filter": ["within", poly]})));
    assert!(needs(json!({"id": "f", "type": "fill", "filter": ["all", ["has", "k"], ["!", ["within", poly]]]})));
    assert!(needs(json!({"id": "p", "type": "circle", "paint": {"circle-radius": ["case", ["within", poly], 5, 1]}})));
    assert!(needs(json!({"id": "l", "type": "symbol", "layout": {"symbol-sort-key": ["distance", point]}})));
    assert!(needs(json!({"id": "v", "type": "line", "paint": {
        "line-width": ["let", "d", ["distance", point], ["interpolate", ["linear"], ["var", "d"], 0, 1, 9, 2]]
    }})));
    assert!(needs(json!({"id": "m", "type": "fill", "paint": {
        "fill-opacity": ["match", ["get", "k"], "a", ["coalesce", ["distance", point], 0], 1]
    }})));
    // These inputs do not provide a foldable, recognized paint expression.
    assert!(!needs(json!({"id": "s", "type": "fill", "paint": {"fill-color": ["literal", "within"]}})));
    assert!(!needs(json!({"id": "s", "type": "fill", "filter": ["literal", ["within", poly]]})));
    assert!(!needs(json!({"id": "s", "type": "fill", "paint": {"fill-color": ["within", poly]}})));
    assert!(!needs(json!({"id": "s", "type": "fill", "paint": {"fill-foo": ["within", poly]}})));
    assert!(!needs(json!({"id": "s", "type": "fill", "filter": ["==", ["get", "k"], 1]})));
}

#[test]
fn layers_of_types_not_covered_are_kept_as_written() {
    let ls = layers(json!([
        {"id": "e", "type": "custom", "source": "s", "paint": {"custom-height": 1}},
        {"id": "f", "type": "fill", "source": "s"},
        {"id": "g", "type": "fill", "source": "s"}
    ]));
    assert_eq!(ls[0].data.ty, LayerType::Unsupported("custom".into()));
    assert!(ls[0].data.paint.get("custom-height").is_none());
    assert_eq!((ls[1].data.ty.name(), ls[1].layout_group_index, ls[2].layout_group_index), ("fill", 1, 1));
    // Every supported layer kind maps to a typed variant.
    for ty in spec().as_object().unwrap().keys().filter_map(|k| k.strip_prefix("paint_")) {
        assert!(!matches!(LayerType::parse(ty), LayerType::Unsupported(_)), "{ty}");
        assert_eq!(LayerType::parse(ty).name(), ty);
    }
}

#[test]
fn default_layers_compile_like_definitions_that_set_nothing_else() {
    fn props<K: Key>(m: &PropertyMap<K>) -> Vec<String> {
        let mut v: Vec<_> = m.values().map(|value| format!("{value:?}")).collect();
        v.sort();
        v
    }
    for ty in spec().as_object().unwrap().keys().filter_map(|k| k.strip_prefix("paint_")) {
        let style = json!({"layers": [{"id": "l", "type": ty, "source": "s"}]});
        let written = &LayerCompiler::with_spec(&style, spec()).compile()[0];
        let default = Layer::with_defaults("l", LayerType::parse(ty), "s");
        assert_eq!(
            (&default.data.id, &default.data.ty, &default.data.source),
            (&written.data.id, &written.data.ty, &written.data.source)
        );
        assert_eq!((default.data.min_zoom, default.data.max_zoom), (written.data.min_zoom, written.data.max_zoom));
        assert!(default.data.filter.is_none() && !default.data.needs_geometry);
        assert_eq!(props(&default.data.layout), props(&written.data.layout));
        assert_eq!(props(&default.data.paint), props(&written.data.paint));
        assert_eq!(default.data.layout.declarations().count() + default.data.paint.declarations().count(), 0);
        assert!(!props(&default.data.paint).is_empty());
    }
}

#[test]
fn generated_blend_modes_round_trip_for_each_declaring_layer() {
    for (kind, props) in spec().as_object().unwrap() {
        let Some(ty) = kind.strip_prefix("paint_") else { continue };
        let Some(key) = LayerType::parse(ty).layer_blend_key() else { continue };
        for name in props[key.name()]["values"].as_object().unwrap().keys() {
            assert_eq!(values::LayerBlend::parse(name).unwrap().as_str(), name);
        }
    }
    assert_eq!(values::LayerBlend::parse("unknown"), None);
}

#[test]
fn generated_keys_match_the_reference_table() {
    fn check<K: Builtin>(kind: &str, ty: &str, index: usize) {
        assert_eq!(kind, K::KIND);
        assert_eq!(K::IDS[index].len(), K::slots(index).len());
        let names: Vec<&String> = spec()[format!("{kind}_{ty}")].as_object().unwrap().keys().collect();
        for name in &names {
            let key = K::from_name(name).unwrap_or_else(|| panic!("{name}"));
            assert_eq!(key.name(), name.as_str());
            assert_ne!(key.types() >> index & 1, 0, "{name} of {ty}");
            let tokens = spec()[format!("{kind}_{ty}")][name.as_str()]["tokens"] == true;
            assert_eq!(key.supports_tokens(), tokens, "{name} of {ty}");
            assert_eq!(K::slots(index)[key.slot()], Some(key), "{name} of {ty}");
            let actual = &crate::keys::SPECS[K::IDS[index][key.slot()] as usize];
            assert!(crate::expected_type(actual).is_some(), "unhandled type for {ty}.{name}");
            let expected = Spec::from_json(&spec()[format!("{kind}_{ty}")][*name]);
            assert_eq!(actual.ty, expected.ty, "{name}");
            assert_eq!(actual.item, expected.item, "{name}");
            assert_eq!(actual.length, expected.length, "{name}");
            assert_eq!(actual.default_json(), expected.default_json(), "{name}");
            assert!(actual.enum_values().iter().eq(expected.enum_values().iter()), "{name}");
            assert_eq!(actual.data_driven, expected.data_driven, "{name}");
            assert_eq!(actual.zoom, expected.zoom, "{name}");
            assert_eq!(actual.interpolated, expected.interpolated, "{name}");
        }
        assert_eq!(K::slots(index).iter().flatten().count(), names.len(), "{kind} of {ty}");
    }
    let types: Vec<_> = spec().as_object().unwrap().keys().filter_map(|k| k.strip_prefix("paint_")).collect();
    for (index, ty) in types.iter().enumerate() {
        assert_eq!(LayerType::parse(ty).index(), Some(index));
        check::<Layout>("layout", ty, index);
        check::<Paint>("paint", ty, index);
    }
    assert_eq!(LayerType::parse("custom").index(), None);
}

#[test]
fn properties_are_found_by_key_or_by_name() {
    let l = &layers(json!([{"id": "l", "type": "line", "paint": {"line-width": 2, "line-blur": null}}]))[0];
    assert!(std::ptr::eq(&l.data.paint[Paint::LineWidth], &l.data.paint["line-width"]));
    assert_eq!(l.paint(Paint::LineWidth).evaluate(&crate::EvalContext::at_zoom(0.0)).as_f64(), Some(2.0));
    assert_eq!(l.data.paint.declared(Paint::LineBlur), Some(Declared::Null));
    assert!(l.data.paint.get(Paint::FillColor).is_none() && l.data.paint.get("fill-color").is_none());
    assert!(l.data.layout.get(Layout::Visibility).is_some() && l.data.layout.get("line-cap").is_some());
    // String lookup reaches custom declarations that lack a generated key.
    let table = json!({
        "layout_line": {"visibility": {"type": "enum", "default": "visible"}},
        "paint_line": {"line-width": {"type": "number", "default": 1}, "line-glow": {"type": "number", "default": 3}},
        "paint_fill-extrusion": {
            "fill-extrusion-height": {"type": "number", "default": 0},
            "fill-color": {"type": "color", "default": "#000"}
        }
    });
    let style = json!({"version": 8, "layers": [
        {"id": "l", "type": "line", "paint": {"line-glow": 5}},
        {"id": "e", "type": "fill-extrusion", "paint": {"fill-extrusion-height": 7}}
    ]});
    let ls = LayerCompiler::with_spec(&style, &table).compile();
    let at = |p: &PropertyValue| p.evaluate(&crate::EvalContext::at_zoom(0.0)).as_f64();
    assert_eq!(
        (at(&ls[0].data.paint["line-glow"]), ls[0].data.paint.declared("line-glow")),
        (Some(5.0), Some(Declared::Value))
    );
    assert_eq!(at(ls[0].paint(Paint::LineWidth)), Some(1.0));
    assert!(ls[0].data.paint.get(Paint::LineColor).is_none() && ls[0].data.layout.get(Layout::Visibility).is_some());
    assert_eq!(at(&ls[1].data.paint["fill-extrusion-height"]), Some(7.0));
    // Typed lookup stays within the slots of the built-in layer kind.
    assert!(ls[1].data.paint.get("fill-color").is_some() && ls[1].data.paint.get(Paint::FillColor).is_none());
    assert_eq!(ls[0].data.paint.declarations().collect::<Vec<_>>(), [("line-glow", Declared::Value)]);
}

#[test]
fn documents_list_sprites_and_glyphs() {
    let doc = Style::parse_lenient(json!({"version": 8, "glyphs": "/g/{fontstack}/{range}.pbf",
        "sprite": [{"id": "a", "url": "/a"}, {"id": "b"}, {"id": "c", "url": "/c"}], "layers": []}));
    let ids: Vec<_> = doc.sprites.iter().map(|s| (s.id.as_str(), s.url.as_str())).collect();
    assert_eq!(ids, [("a", "/a"), ("c", "/c")]);
    assert_eq!(doc.glyphs.as_deref(), Some("/g/{fontstack}/{range}.pbf"));
    let doc = Style::parse_lenient(json!({"version": 8, "sprite": "/s", "layers": []}));
    assert_eq!(doc.sprites, [Sprite { id: "default".into(), url: "/s".into() }]);
}

#[test]
fn documents_expose_root_metadata_camera_transition_and_font_faces() {
    let raw = json!({
        "version": 8,
        "name": "Bright",
        "metadata": {"maputnik:renderer": "mlgljs", "nested": [1, true]},
        "center": [139.767, 35.681],
        "centerAltitude": 12.5,
        "zoom": 14,
        "bearing": -15.5,
        "pitch": 45,
        "roll": 2.25,
        "transition": {"duration": 500},
        "font-faces": {
            "Simple": "https://example.org/simple.woff2",
            "Split": [
                {"url": "https://example.org/latin.woff2", "unicode-range": ["U+0000-00FF"]},
                {"url": "https://example.org/cjk.woff2"}
            ]
        },
        "sources": {},
        "layers": []
    });
    for doc in [Style::parse(&raw).unwrap(), Style::parse_lenient(raw.clone())] {
        assert_eq!(doc.name(), Some("Bright"));
        assert_eq!(doc.metadata(), Some(&raw["metadata"]));
        assert_eq!(doc.center(), Some([139.767, 35.681]));
        assert_eq!(doc.center_altitude(), Some(12.5));
        assert_eq!(doc.zoom(), Some(14.0));
        assert_eq!(doc.bearing(), Some(-15.5));
        assert_eq!(doc.pitch(), Some(45.0));
        assert_eq!(doc.roll(), Some(2.25));
        assert_eq!(doc.transition(), Some(Transition { duration: 500.0, delay: 0.0 }));
        assert_eq!(
            doc.font_faces(),
            [
                (
                    "Simple".into(),
                    vec![FontFace { url: "https://example.org/simple.woff2".into(), unicode_range: vec![] }]
                ),
                (
                    "Split".into(),
                    vec![
                        FontFace {
                            url: "https://example.org/latin.woff2".into(),
                            unicode_range: vec!["U+0000-00FF".into()],
                        },
                        FontFace { url: "https://example.org/cjk.woff2".into(), unicode_range: vec![] },
                    ]
                ),
            ]
        );
        let parts = doc.into_parts();
        assert_eq!(parts.name.as_deref(), Some("Bright"));
        assert_eq!(parts.center, Some([139.767, 35.681]));
        assert_eq!(parts.transition, Some(Transition { duration: 500.0, delay: 0.0 }));
        assert_eq!(parts.font_faces.len(), 2);
    }

    let minimal = Style::parse_lenient(json!({
        "version": 8,
        "center": [139.7],
        "transition": {"duration": -5, "delay": 100},
        "layers": []
    }));
    assert_eq!(minimal.name(), None);
    assert_eq!(minimal.metadata(), None);
    assert_eq!(minimal.center(), None);
    assert_eq!(minimal.zoom(), None);
    assert_eq!(minimal.bearing(), None);
    assert_eq!(minimal.transition(), Some(Transition { duration: 300.0, delay: 100.0 }));
    assert!(minimal.font_faces().is_empty());
}

#[test]
fn paint_transitions_parse_resolve_and_ignore_non_transitionable_properties() {
    let doc = Style::parse(json!({
        "version": 8,
        "transition": {"duration": 1000, "delay": 200},
        "sources": {"s": {"type": "vector", "url": "local://tiles"}},
        "layers": [{
            "id": "parks",
            "type": "fill",
            "source": "s",
            "source-layer": "landuse",
            "paint": {
                "fill-color": "#0a0",
                "fill-color-transition": {"duration": 500},
                "fill-opacity": 0.5,
                "fill-opacity-transition": {"delay": 0},
                "fill-outline-color-transition": {}
            }
        }]
    }))
    .unwrap();
    let layer = &doc.layers()[0];
    let global = doc.transition();

    let color = layer.paint_transition(Paint::FillColor).unwrap();
    assert_eq!(color, PaintTransition { duration: Some(500.0), delay: None });
    assert_eq!(color.resolve(global), Transition { duration: 500.0, delay: 200.0 });
    assert_eq!(color.resolve(None), Transition { duration: 500.0, delay: 0.0 });

    let opacity = layer.paint_transition("fill-opacity").unwrap();
    assert_eq!(opacity, PaintTransition { duration: None, delay: Some(0.0) });
    assert_eq!(opacity.resolve(global), Transition { duration: 1000.0, delay: 0.0 });

    let outline = layer.paint_transition(Paint::FillOutlineColor).unwrap();
    assert_eq!(outline, PaintTransition { duration: None, delay: None });
    assert_eq!(outline.resolve(global), Transition { duration: 1000.0, delay: 200.0 });

    assert_eq!(layer.paint_transition(Paint::FillTranslate), None);
    let entries: Vec<_> = layer.paint_transitions().collect();
    assert_eq!(entries, vec![("fill-color", color), ("fill-opacity", opacity), ("fill-outline-color", outline)]);

    // Lenient parsing ignores invalid values, non-objects, and non-transitionable properties.
    let lenient = Style::parse_lenient(json!({
        "layers": [{
            "id": "parks",
            "type": "fill",
            "paint": {
                "fill-color-transition": {"duration": -10, "delay": 75},
                "fill-opacity-transition": "invalid",
                "fill-antialias-transition": {"duration": 100},
                "unknown-prop-transition": {"duration": 100}
            }
        }]
    }));
    let layer = &lenient.layers()[0];
    assert_eq!(layer.paint_transition(Paint::FillColor), Some(PaintTransition { duration: None, delay: Some(75.0) }));
    assert_eq!(layer.paint_transition(Paint::FillOpacity), None);
    assert_eq!(layer.paint_transition("fill-antialias"), None);
    assert_eq!(layer.paint_transition("unknown-prop"), None);
    assert_eq!(layer.paint_transitions().len(), 1);
}
