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

#[cfg(feature = "internal-testing")]
#[test]
fn diff_options_classifies_tiled_geojson_image_and_unsupported_changes() {
    use super::SourceChanges as C;
    let parse = |j: J| Source::parse("s", j).unwrap();

    // Tiled sources: exact per-category classification.
    let v0 = parse(json!({"type":"vector","url":"a","minzoom":0,"maxzoom":14,"attribution":"old","promoteId":"id"}));
    assert_eq!(v0.diff_options(&v0), C::NONE);
    assert_eq!(
        v0.diff_options(&parse(
            json!({"type":"vector","url":"a","minzoom":0,"maxzoom":14,"attribution":"new","promoteId":"id"})
        )),
        C::ATTRIBUTION
    );
    assert_eq!(
        v0.diff_options(&parse(
            json!({"type":"vector","url":"a","minzoom":2,"maxzoom":14,"attribution":"old","promoteId":"other"})
        )),
        C::ZOOM_BOUNDS | C::IDENTITY
    );
    assert_eq!(
        v0.diff_options(&parse(json!({"type":"vector","url":"b","minzoom":0,"maxzoom":14,"attribution":"old","promoteId":"id","sparse":true,"encoding":"mlt"}))),
        C::RESOURCE | C::TILING | C::ENCODING
    );

    // DEM factors.
    let dem0 = parse(json!({"type":"raster-dem","url":"d","encoding":"custom","redFactor":1.0}));
    let dem1 = parse(json!({"type":"raster-dem","url":"d","encoding":"custom","redFactor":2.0}));
    assert_eq!(dem0.diff_options(&dem1), C::ENCODING);

    // GeoJSON: ignores `data`, detects option changes, conservative on compiled expressions.
    let g0 = parse(json!({"type":"geojson","data":"a.json","cluster":true,"clusterRadius":50}));
    let g1 = parse(
        json!({"type":"geojson","data":{"type":"FeatureCollection","features":[]},"cluster":true,"clusterRadius":50}),
    );
    assert_eq!(g0.diff_options(&g1), C::NONE);
    assert_eq!(
        g0.diff_options(&parse(json!({"type":"geojson","data":"a.json","cluster":true,"clusterRadius":80,"lineMetrics":true,"generateId":true}))),
        C::CLUSTERING | C::LINE_METRICS | C::IDENTITY
    );
    // Changing `maxzoom` without an explicit `clusterMaxZoom` also updates the derived cluster max zoom.
    assert_eq!(
        g0.diff_options(&parse(
            json!({"type":"geojson","data":"a.json","cluster":true,"clusterRadius":50,"buffer":64,"maxzoom":12})
        )),
        C::TILING | C::ZOOM_BOUNDS | C::CLUSTERING
    );
    let g_fixed = parse(json!({"type":"geojson","data":"a.json","cluster":true,"clusterMaxZoom":10,"maxzoom":18}));
    assert_eq!(
        g_fixed.diff_options(&parse(
            json!({"type":"geojson","data":"a.json","cluster":true,"clusterMaxZoom":10,"maxzoom":14,"buffer":64})
        )),
        C::TILING | C::ZOOM_BOUNDS
    );
    let gf0 = parse(json!({"type":"geojson","data":"a.json","filter":["==",["get","a"],1]}));
    let gf1 = parse(json!({"type":"geojson","data":"a.json","filter":["==",["get","a"],1]}));
    assert_eq!(gf0.diff_options(&gf0), C::NONE);
    assert_eq!(gf0.diff_options(&gf1), C::FILTER);
    let gc0 = parse(json!({"type":"geojson","data":"a.json","cluster":true,"clusterProperties":{"n":["+",1]}}));
    let gc1 = parse(json!({"type":"geojson","data":"a.json","cluster":true,"clusterProperties":{"n":["+",1]}}));
    assert_eq!(gc0.diff_options(&gc0), C::NONE);
    assert_eq!(gc0.diff_options(&gc1), C::CLUSTERING);

    // Image source.
    let img0 = parse(json!({"type":"image","url":"a.png","coordinates":[[0,1],[1,1],[1,0],[0,0]]}));
    let img1 = parse(json!({"type":"image","url":"b.png","coordinates":[[0,2],[1,1],[1,0],[0,0]]}));
    assert_eq!(img0.diff_options(&img0), C::NONE);
    assert_eq!(img0.diff_options(&img1), C::RESOURCE | C::COORDINATES);

    // Cross-type and Unsupported.
    assert_eq!(v0.diff_options(&g0), C::TYPE);
    let u0 = parse(json!({"type":"custom"}));
    let u1 = parse(json!({"type":"other"}));
    assert_eq!(u0.diff_options(&u0), C::UNSUPPORTED);
    assert_eq!(u0.diff_options(&u1), C::TYPE | C::UNSUPPORTED);
    assert_eq!(v0.diff_options(&u0), C::TYPE | C::UNSUPPORTED);
}
