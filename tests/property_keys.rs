use ml_style_vm::{
    Properties, Value,
    analysis::PropertyKeys,
    compile_expression, compile_filter,
    style::{CompiledLayers, Style, resolve_tokens},
};
use serde_json::{Value as J, json};

fn known(names: &[&str]) -> PropertyKeys {
    PropertyKeys::Known(names.iter().map(|s| s.to_string()).collect())
}

fn keys(input: J) -> PropertyKeys {
    compile_expression(&input, &J::Null, None).unwrap().property_keys()
}

#[test]
fn feature_reads_include_all_branches_and_bindings() {
    let input = json!([
        "let",
        "label",
        ["get", "name"],
        "unused",
        ["get", "alt"],
        ["case", ["has", "name"], ["var", "label"], ["get", "fallback"]]
    ]);
    assert_eq!(keys(input), known(&["name", "alt", "fallback"]));
    assert_eq!(keys(json!(["literal", ["get", "ignored"]])), known(&[]));
    assert_eq!(keys(json!(["feature-state", "selected"])), known(&[]));
    assert_eq!(keys(json!(["global-state", "language"])), known(&[]));
    assert_eq!(keys(json!(["get", ""])), known(&[""]));
    assert_eq!(keys(json!(["get", "$id"])), known(&["$id"]));
}

#[test]
fn explicit_objects_only_contribute_their_own_feature_reads() {
    for op in ["get", "has"] {
        assert_eq!(keys(json!([op, "x", ["literal", {"x":1}]])), known(&[]));
        assert_eq!(keys(json!([op, "x", ["object", ["get", "data"]]])), known(&["data"]));
        assert_eq!(
            keys(json!([op, ["string", ["get", "field"]], ["object", ["global-state", "labels"]]])),
            known(&["field"])
        );
        assert_eq!(keys(json!([op, ["string", ["get", "field"]]])), PropertyKeys::All);
        assert_eq!(keys(json!([op, "x", ["properties"]])), PropertyKeys::All);
    }
    assert_eq!(keys(json!(["properties"])), PropertyKeys::All);
    assert!(PropertyKeys::All.contains("anything"));
}

#[test]
fn legacy_filters_distinguish_metadata_from_properties() {
    let filter = json!([
        "all",
        ["==", "$type", "LineString"],
        ["!in", "$id", 2, 5],
        [">=", "rank", 2],
        ["in", "class", "path", "track"],
        ["!has", "hidden"]
    ]);
    let expr = compile_filter(&filter, None).unwrap();
    assert_eq!(expr.property_keys(), known(&["class", "rank", "hidden"]));
    let mut large = vec![json!("in"), json!("number")];
    large.extend((0..201).map(J::from));
    assert_eq!(compile_filter(&J::Array(large), None).unwrap().property_keys(), known(&["number"]));
}

#[test]
fn layer_keys_include_filter_properties_legacy_functions_and_tokens() {
    let style = json!({"layers": [{
        "id":"label", "type":"symbol", "source":"v", "source-layer":"poi",
        "filter":["==", "class", "city"],
        "layout":{
            "text-field":"{name} / {{名称}} {} {unfinished",
            "icon-image":"poi-{icon}",
            "text-size":{"property":"population","stops":[[{"zoom":5,"value":1},12],[{"zoom":10,"value":5},18]]}
        },
        "paint":{"text-color":["get", "color"], "text-opacity":{"type":"identity","property":"opacity"}}
    }, {"id":"copy","ref":"label","paint":{"text-halo-width":["get","halo"]}}]});
    let (layers, errors) = CompiledLayers::compile(&style);
    assert!(errors.is_empty(), "{errors:?}");
    let layer = &layers[0];
    assert_eq!(layer.layout("text-field").property_keys(), known(&[]));
    assert_eq!(layer.layout("text-size").property_keys(), known(&["population"]));
    assert_eq!(layer.paint("text-opacity").property_keys(), known(&["opacity"]));
    let keys = layer.property_keys();
    assert_eq!(keys, known(&["name", "名称", "icon", "class", "color", "population", "opacity"]));
    assert_eq!(layers[1].property_keys(), known(&["name", "名称", "icon", "class", "population", "halo"]));

    let mut object = json!({"name":"Tokyo", "名称":"東京", "unrelated":1});
    object.as_object_mut().unwrap().retain(|key, _| keys.contains(key));
    let Value::Object(props) = Value::from_json(&object) else { unreachable!() };
    assert_eq!(
        resolve_tokens(&Properties::Object(props), "{name} / {{名称}} {} {unfinished"),
        "Tokyo / {東京} {} {unfinished"
    );
}

#[test]
fn substitution_follows_the_declaration_and_all_camera_stops() {
    let doc = Style::parse_lenient(json!({"layers":[
        {"type":"symbol","layout":{"text-field":["literal","{not_a_key}"],
            "icon-image":{"type":"categorical","property":"kind","stops":[["a","{also_ignored}"]]}}},
        {"type":"symbol","layout":{"text-field":{"stops":[[0,"{short}"],[8,"{long}"]],"default":"{fallback}"}}},
        {"type":"symbol","layout":{"text-field":["format",["get","label"],{},"{literal}",{}]}}
    ]}));
    assert_eq!(doc.layers()[0].property_keys(), known(&["kind"]));
    assert_eq!(doc.layers()[1].property_keys(), known(&["short", "long", "fallback"]));
    assert_eq!(doc.layers()[2].property_keys(), known(&["label"]));
}

#[test]
fn aggregate_exact_sources_and_intersect_half_open_zoom_ranges() {
    let doc = Style::parse_lenient(json!({"layers":[
        {"type":"line","source":"v","source-layer":"roads","maxzoom":8.5,"filter":["has","low"]},
        {"type":"line","source":"v","source-layer":"roads","minzoom":8.5,"maxzoom":15,"filter":["has","high"]},
        {"type":"line","source":"v","source-layer":"roads","minzoom":15,"filter":["has",["string",["get","dynamic"]]]},
        {"type":"line","source":"other","source-layer":"roads","filter":["has","elsewhere"]},
        {"type":"line","source":"v","source-layer":"water","filter":["has","lake"]},
        {"type":"line","source":"geo","filter":["has","route"]}
    ]}));
    let roads = |zooms| doc.property_keys("v", Some("roads"), zooms);
    assert_eq!(roads(0.0..8.5), known(&["low"]));
    assert_eq!(roads(8.5..15.0), known(&["high"]));
    assert_eq!(roads(8.0..9.0), known(&["low", "high"]));
    assert_eq!(roads(9.0..9.0), known(&[]));
    assert_eq!(roads(14.0..16.0), PropertyKeys::All);
    assert_eq!(doc.property_keys("geo", None, 0.0..20.0), known(&["route"]));
    assert_eq!(PropertyKeys::for_layers(doc.layers()), PropertyKeys::All);
}

#[test]
fn global_state_reads_include_bound_values_bindings_and_all_branches() {
    let input = json!([
        "let",
        "unused",
        ["global-state", "unused"],
        [
            "case",
            ["==", ["global-state", "mode"], "a"],
            ["global-state", "mode"],
            ["coalesce", ["feature-state", "hover"], ["get", "name"], ["global-state", ""]]
        ]
    ]);
    let state = ml_style_vm::GlobalState::from_values(&json!({"mode":"a"})).unwrap();
    for binding in [None, Some(&state)] {
        let e = compile_expression(&input, &J::Null, binding).unwrap();
        assert_eq!(e.global_state_keys(), ["".into(), "mode".into(), "unused".into()].into());
    }
    let inert = compile_expression(&json!(["literal", ["global-state", "ignored"]]), &J::Null, None).unwrap();
    assert!(inert.global_state_keys().is_empty());
}

#[test]
fn global_state_groups_preserve_overlaps_and_separate_visibility() {
    let doc = Style::parse_lenient(json!({"layers":[
        {"id":"roads","type":"line",
         "filter":["==",["get","kind"],["global-state","kind"]],
         "layout":{"visibility":["global-state","show"], "line-cap":["global-state","cap"]},
         "paint":{"line-width":["number",["global-state","width"],1],
                  "line-opacity":["case",["==",["global-state","kind"],"road"],1,0]}},
        {"id":"constant","type":"line","paint":{"line-width":{"stops":[[1,1],[5,2]]}}},
        {"id":"bad","type":"line","paint":{"line-width":["global-state",1]}}
    ]}));
    let l = &doc.layers()[0];
    let k = l.global_state_keys().unwrap();
    assert_eq!(k.filter, ["kind".into()].into());
    assert_eq!(k.layout, ["cap".into()].into());
    assert_eq!(k.visibility, ["show".into()].into());
    assert_eq!(k.paint, ["kind".into(), "width".into()].into());
    assert_eq!(l.paint("line-width").global_state_keys(), ["width".into()].into());
    assert_eq!(l.filter().unwrap().global_state_keys(), k.filter);
    assert_eq!(doc.layers()[1].global_state_keys(), Some(Default::default()));
    assert!(doc.layers()[1].paint("line-width").global_state_keys().is_empty());
    assert!(doc.layers()[2].global_state_keys().is_none());
}

fn state_keys(input: J) -> PropertyKeys {
    compile_expression(&input, &J::Null, None).unwrap().feature_state_keys()
}

#[test]
fn feature_state_reads_cover_branches_bindings_and_computed_keys() {
    let input = json!([
        "let",
        "hovered",
        ["boolean", ["feature-state", "hover"], false],
        "unused",
        ["feature-state", "unused"],
        "key",
        "folded",
        [
            "case",
            ["var", "hovered"],
            ["coalesce", ["feature-state", ["var", "key"]], ["feature-state", ""]],
            [
                "match",
                ["string", ["feature-state", "mode"], "none"],
                "a",
                ["interpolate", ["linear"], ["zoom"], 0, ["number", ["feature-state", "low"], 1], 10, 4],
                ["step", ["zoom"], ["number", ["feature-state", "base"], 0], 8, ["number", ["feature-state", "hi"], 2]]
            ]
        ]
    ]);
    assert_eq!(state_keys(input), known(&["", "base", "folded", "hi", "hover", "low", "mode", "unused"]));

    let formatted = json!([
        "format",
        ["to-string", ["feature-state", "label"]],
        {"text-color": ["to-color", ["feature-state", "tint"], "black"]}
    ]);
    assert_eq!(state_keys(formatted), known(&["label", "tint"]));

    // Non-state expressions and inert literals short-circuit to empty Known.
    assert_eq!(state_keys(json!(["literal", ["feature-state", "ignored"]])), known(&[]));
    assert_eq!(state_keys(json!(["get", "hover"])), known(&[]));
    assert_eq!(state_keys(json!(["global-state", "hover"])), known(&[]));
    assert_eq!(state_keys(json!(42)), known(&[]));

    // Pure string folding still resolves a literal key, while dynamic keys require All.
    assert_eq!(state_keys(json!(["feature-state", ["concat", "is_", "active"]])), known(&["is_active"]));
    assert_eq!(state_keys(json!(["feature-state", ["string", ["get", "k"]]])), PropertyKeys::All);
    assert_eq!(state_keys(json!(["feature-state", ["string", ["global-state", "k"], "a"]])), PropertyKeys::All);
    assert_eq!(state_keys(json!(["feature-state", ["case", ["==", ["zoom"], 10], "a", "b"]])), PropertyKeys::All);
    assert_eq!(
        state_keys(json!(["let", "k", ["string", ["get", "field"]], ["feature-state", ["var", "k"]]])),
        PropertyKeys::All
    );
    assert_eq!(
        state_keys(json!(["coalesce", ["feature-state", "known"], ["feature-state", ["string", ["get", "k"]]]])),
        PropertyKeys::All
    );
}

#[test]
fn layer_feature_state_keys_aggregate_paint_and_handle_fallbacks() {
    let doc = Style::parse_lenient(json!({"layers":[
        {"id":"roads","type":"line",
         "filter":["==",["get","kind"],"road"],
         "paint":{
             "line-width":["case",["boolean",["feature-state","hover"],false],4,1],
             "line-color":["coalesce",["feature-state","color"],["global-state","color"],"#000"],
             "line-opacity":["interpolate",["linear"],["zoom"],5,["number",["feature-state","alpha"],0.5],12,1]
         }},
        {"id":"dynamic","type":"line",
         "paint":{
             "line-width":["number",["feature-state","hover"],1],
             "line-opacity":["number",["feature-state",["string",["get","field"]]],1]
         }},
        {"id":"legacy","type":"line",
         "paint":{"line-width":{"stops":[[1,1],[5,2]]},"line-color":"#ff0000"}},
        {"id":"bad","type":"line",
         "paint":{"line-width":["feature-state",1]}}
    ]}));

    let roads = &doc.layers()[0];
    let roads_keys = roads.feature_state_keys();
    assert_eq!(roads_keys, known(&["alpha", "color", "hover"]));
    assert!(roads_keys.contains("hover"));
    assert!(!roads_keys.contains("other"));
    assert_eq!(roads.paint("line-width").feature_state_keys(), known(&["hover"]));
    assert_eq!(roads.paint("line-color").feature_state_keys(), known(&["color"]));
    assert_eq!(roads.paint("line-opacity").feature_state_keys(), known(&["alpha"]));
    assert_eq!(roads.filter().unwrap().feature_state_keys(), known(&[]));

    let dynamic = &doc.layers()[1];
    assert_eq!(dynamic.paint("line-width").feature_state_keys(), known(&["hover"]));
    assert_eq!(dynamic.paint("line-opacity").feature_state_keys(), PropertyKeys::All);
    assert_eq!(dynamic.feature_state_keys(), PropertyKeys::All);
    assert!(dynamic.feature_state_keys().contains("anything"));

    let legacy = &doc.layers()[2];
    assert_eq!(legacy.paint("line-width").feature_state_keys(), known(&[]));
    assert_eq!(legacy.paint("line-color").feature_state_keys(), known(&[]));
    assert_eq!(legacy.feature_state_keys(), known(&[]));

    let bad = &doc.layers()[3];
    assert_eq!(bad.feature_state_keys(), PropertyKeys::All);
    assert!(!bad.feature_state_keys().is_empty());
    assert!(legacy.feature_state_keys().is_empty());
    assert!(!roads_keys.is_empty());
}

#[test]
fn layer_global_state_keys_is_empty_checks_every_group() {
    let doc = Style::parse_lenient(json!({"layers":[
        {"id":"plain","type":"line","paint":{"line-color":"red"}},
        {"id":"filter","type":"line","filter":["==",["global-state","k"],1]},
        {"id":"layout","type":"symbol","layout":{"text-field":["global-state","k"]}},
        {"id":"paint","type":"line","paint":{"line-width":["number",["global-state","k"],1]}},
        {"id":"vis","type":"line","layout":{"visibility":["global-state","k"]}}
    ]}));
    assert!(doc.layers()[0].global_state_keys().unwrap().is_empty());
    for layer in &doc.layers()[1..] {
        assert!(!layer.global_state_keys().unwrap().is_empty(), "{}", layer.id());
    }
}
