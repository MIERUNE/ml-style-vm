use super::{Source, SourceMetadata};
use crate::style::{LayerEdit, LayerEditor, Severity, Style, validate};
use serde_json::{Value as J, json};

#[test]
fn errors_match_the_complete_document_including_warnings_and_order() {
    let id = "test\".roads[0]";
    for input in [
        J::Null,
        json!({}),
        json!({"type":"vector","tiles":[false],"promoteId":{"water":4},"minzoom":"x"}),
        json!({"type":"raster","url":42}),
        json!({"type":"raster-dem","redFactor":2}),
        json!({"type":"image","url":[],"coordinates":[[1,2]]}),
        json!({"type":"video","urls":[42]}),
        json!({"type":"geojson","data":false,"filter":["=="],"cluster":true,
               "clusterProperties":{"bad.key":["+",["get"]],"other":[false]}}),
    ] {
        let mut doc = json!({"version":8,"sources":{},"layers":[]});
        doc["sources"][id] = input.clone();
        let diagnostics = validate(&doc);
        assert!(diagnostics.iter().any(|d| d.severity == Severity::Error));
        assert_eq!(&*Source::parse(id, input).unwrap_err(), diagnostics);
    }
}

#[test]
fn warnings_and_custom_types_do_not_prevent_parsing() {
    let video = json!({"type":"video","urls":["movie"],"coordinates":[[0,1],[1,1],[1,0],[0,0]]});
    let doc = json!({"version":8,"sources":{"v":video},"layers":[]});
    assert!(validate(&doc).iter().any(|d| d.severity == Severity::Warning));
    for input in [video, json!({"type":"custom"})] {
        let source = Source::parse("v", input.clone()).unwrap();
        assert!(matches!(&source, Source::Unsupported(kind) if input["type"] == *kind));
        assert!(LayerEdit::add_source("v", &source).is_none());
    }
}

#[test]
fn parsed_tile_options_preserve_overrides_and_missing_promotions() {
    let input = json!({"type":"vector","url":"metadata","tiles":["style"],"maxzoom":12.5,
        "promoteId":{"roads":"rid"}});
    let source = Source::parse("v", input.clone()).unwrap();
    let tiled = source.tiled().unwrap();
    let style = Style::parse(json!({"version":8,"sources":{"v":input},"layers":[]})).unwrap();
    assert_eq!(Some(tiled), style.sources()[0].1.tiled());
    let ids = tiled.promote_id.as_ref().unwrap();
    assert_eq!(ids.property_for_layer("roads"), Some("rid"));
    assert_eq!(ids.property_for_layer("water"), None);
    let resolved = tiled.tile_json(Some(&json!({"tiles":["remote"],"minzoom":2.25,"maxzoom":19})));
    assert_eq!(resolved.tiles, ["style"]);
    assert_eq!((resolved.min_zoom, resolved.max_zoom), (2.25, 12.5));
}

#[test]
fn expressions_are_checked_without_descending_into_inline_data() {
    let mut nested = J::Null;
    for _ in 0..=crate::MAX_JSON_DEPTH {
        nested = J::Array(vec![nested]);
    }
    let mut input = json!({"type":"geojson","data":{"type":"FeatureCollection","features":[]},
        "filter":["has","count"],"cluster":true,"clusterProperties":{"sum":["+",["get","count"]]}});
    input["data"]["foreign"] = nested;
    let features = input["data"]["features"].as_array_mut().unwrap();
    features.reserve(128);
    let original = features.as_ptr();
    let Source::GeoJson(mut source) = Source::parse("s", input).unwrap() else { panic!() };
    assert_eq!(source.data["features"].as_array().unwrap().as_ptr(), original);
    assert!(source.options.filter.is_some());
    assert_eq!(source.options.cluster.unwrap().properties.len(), 1);

    let mut bad = json!({"type":"geojson","data":"points.json","filter":null});
    bad["filter"] = source.data["foreign"].take();
    let errors = Source::parse("s", bad).unwrap_err();
    assert_eq!(errors[0].path, r#"sources["s"].filter"#);
    assert!(errors[0].message.contains("nesting"));
}

#[test]
fn editor_uses_only_the_parsed_metadata_and_validates_the_final_batch() {
    let mut editor = LayerEditor::new(&json!({"version":8,"layers":[],"sources":{}})).unwrap();
    let gradient = json!({"id":"line","source":"g","type":"line","paint":{
        "line-gradient":["interpolate",["linear"],["line-progress"],0,"red",1,"blue"]}});
    for enabled in [false, true] {
        let source = Source::parse("g", json!({"type":"geojson","data":"roads.json","lineMetrics":enabled})).unwrap();
        let edit = LayerEdit::add_source("g", &source).unwrap();
        assert!(
            matches!(edit, LayerEdit::AddSource { metadata: SourceMetadata::GeoJson { line_metrics }, .. } if line_metrics == enabled)
        );
        drop(source);
        let batch = [LayerEdit::add_layer(gradient.clone(), None), edit];
        assert_eq!(editor.apply_edits(batch).is_ok(), enabled);
        assert_eq!(editor.layer("line").is_some(), enabled);
    }
    for (expected, input) in [
        (SourceMetadata::Vector, json!({"type":"vector","url":"v"})),
        (SourceMetadata::Raster, json!({"type":"raster","tiles":["r"]})),
        (SourceMetadata::RasterDem, json!({"type":"raster-dem","url":"dem"})),
        (SourceMetadata::Image, json!({"type":"image","coordinates":[[0,1],[1,1],[1,0],[0,0]]})),
    ] {
        let kind = input["type"].as_str().unwrap().to_owned();
        let source = Source::parse(&kind, input).unwrap();
        let edit = LayerEdit::add_source(&kind, &source).unwrap();
        assert!(matches!(edit, LayerEdit::AddSource { metadata, .. } if metadata == expected));
        editor.apply_edits([edit]).unwrap();
    }
}
