#![cfg(feature = "archive")]
use ml_style_vm::{
    EvalContext, Feature, Properties, Value,
    analysis::PropertyKeys,
    archive::{Archive, ArchiveBuilder, ArchiveError},
    plan::FilterPlan,
    style::Style,
};
use serde_json::json;
use std::sync::Arc;
fn style() -> Style {
    Style::parse_lenient(
        json!({"version":8,"sources":{"v":{"type":"vector","tiles":["https://example.org/{z}/{x}/{y}"]},"g":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}},"light":{"intensity":0.4},"sprite":"images","glyphs":"glyphs","state":{"n":{"default":1}},
 "layers":[{"id":"a","type":"line","source":"v","source-layer":"x","filter":["==",["get","class"],"road"],"paint":{"line-width":["interpolate",["linear"],["zoom"],0,["number",["get","w"]],10,12]}},
 {"id":"b","type":"line","source":"v","source-layer":"x","filter":["==",["get","class"],"trail"],"paint":{"line-width":{"stops":[[1,1],[10,10]]}}}]}),
    )
}

fn snapshot() -> Archive {
    let doc = style();
    let filters: Vec<_> = doc.layers().iter().map(|l| l.filter().unwrap().clone()).collect();
    let mut b = ArchiveBuilder::default();
    b.document(&doc).unwrap();
    assert_eq!(b.document(&doc), Err(ArchiveError::Duplicate));
    assert_eq!(b.expression(&filters[0]).unwrap(), 0);
    let distinct = Arc::new((*filters[0]).clone());
    assert_ne!(b.expression(&distinct).unwrap(), 0);
    b.filter_plan(&FilterPlan::new(&filters)).unwrap();
    b.finish()
}

fn round_trip(archive: Archive) -> Archive {
    Archive::from_bytes(&archive.to_bytes().unwrap()).unwrap()
}

#[test]
fn shared_plans() {
    fn shared<T: Send + Sync>() {}
    shared::<Archive>();
    shared::<ArchiveBuilder>();
    shared::<ml_style_vm::archive::Restored>();
    let out = round_trip(snapshot()).restore().unwrap();
    let doc = out.document.unwrap();
    let e = doc.layers()[0].filter().unwrap();
    assert!(Arc::ptr_eq(e, &out.expressions[0]));
    assert!(!Arc::ptr_eq(e, out.expressions.last().unwrap()));
    let Value::Object(props) = Value::from_json(&json!({"class":"road","w":2})) else { unreachable!() };
    let props = Properties::Object(props);
    let f = Feature::new(props);
    let ctx = EvalContext::at_zoom(5.).with_feature(&f);
    let mut mask = [false; 2];
    out.filter_plans[0].evaluate(&ctx, &mut mask);
    assert_eq!(mask, [true, false]);
}

#[test]
fn property_analyses_keep_registration_order_and_distinguish_empty_from_all() {
    let doc = style();
    let keys = PropertyKeys::for_layers(doc.layers());
    assert_eq!(keys, PropertyKeys::Known(["class".into(), "w".into()].into()));
    let empty = PropertyKeys::Known(Default::default());
    let extra = PropertyKeys::Known(["a".into(), "class".into(), "地名".into()].into());
    let mut b = ArchiveBuilder::default();
    b.document(&doc).unwrap();
    let expected = [keys.clone(), PropertyKeys::All, empty, extra, keys];
    for (i, k) in expected.iter().enumerate() {
        assert_eq!(b.property_keys(k).unwrap() as usize, i);
    }
    let out = round_trip(b.finish()).restore().unwrap();
    assert_eq!(out.property_keys, expected);
    assert_eq!(PropertyKeys::for_layers(out.document.unwrap().layers()), out.property_keys[0]);
}

#[test]
fn binary_envelope_checks_lengths_version_and_checksum() {
    let bytes = snapshot().to_bytes().unwrap();
    assert_eq!(bytes, snapshot().to_bytes().unwrap());
    for end in 0..bytes.len() {
        assert!(Archive::from_bytes(&bytes[..end]).is_err());
    }
    let mut bad = bytes.clone();
    bad[4] = 0;
    assert!(matches!(Archive::from_bytes(&bad), Err(ArchiveError::Version)));
    let mut bad = bytes.clone();
    bad.push(0);
    assert!(Archive::from_bytes(&bad).is_err());
    let mut bad = bytes;
    *bad.last_mut().unwrap() ^= 1;
    assert!(matches!(Archive::from_bytes(&bad).unwrap().restore(), Err(ArchiveError::Corrupt)));
}

#[test]
fn string_match_rebuilds_its_index_after_restore() {
    let labels: Vec<_> = (0..96).map(|i| format!("key-{i}")).collect();
    let input = json!(["match", ["get", "class"], labels, 1, "other", 2, 3]);
    let expr = Arc::new(ml_style_vm::compile_expression(&input, &json!({"type":"number"}), None).unwrap());
    let mut builder = ArchiveBuilder::default();
    let id = builder.expression(&expr).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap();
    for (class, expected) in [("key-95", 1.), ("other", 2.), ("missing", 3.)] {
        let Value::Object(props) = Value::from_json(&json!({"class":class})) else { unreachable!() };
        let f = Feature::new(Properties::Object(props));
        assert_eq!(restored.expressions[id as usize].evaluate(&EvalContext::new(&f)).as_f64(), Some(expected));
    }
}

#[test]
fn filter_plan_archive_is_independent_of_cached_zooms() {
    let expr = ml_style_vm::compile_filter(&json!(["step", ["zoom"], false, 10, true]), None).unwrap();
    let plan = FilterPlan::new(&[Arc::new(expr)]);
    let save = || {
        let mut builder = ArchiveBuilder::default();
        builder.filter_plan(&plan).unwrap();
        builder.finish().to_bytes().unwrap()
    };
    let cold = save();
    let feature = Feature::default();
    let mut out = [false];
    plan.scan(&ml_style_vm::Environment::at_zoom(11.)).evaluate(&feature, &mut out);
    assert_eq!(out, [true]);
    assert_eq!(save(), cold);
    let restored = Archive::from_bytes(&cold).unwrap().restore().unwrap();
    for z in [5., 10., 9., 12.] {
        let mut scan = restored.filter_plans[0].scan(&ml_style_vm::Environment::at_zoom(z));
        scan.evaluate(&feature, &mut out);
        assert_eq!(out, [z >= 10.]);
        assert!(scan.zoom_range().contains(&z));
    }
}

#[test]
fn index_of_preserves_offsets_and_errors_after_restore() {
    let mut items: Vec<_> = (0..24).map(|i| i.to_string()).collect();
    items[18] = items[0].clone();
    let input = json!(["index-of", "0", ["literal", items], ["number", ["get", "offset"]]]);
    let original = ml_style_vm::compile_expression(&input, &json!({"type":"number"}), None).unwrap();
    let restored = ml_style_vm::Expression::from_archive(round_trip(original.to_archive().unwrap())).unwrap();
    for (offset, expected) in [(0, 0.), (1, 18.), (-6, 18.), (19, -1.)] {
        let Value::Object(props) = Value::from_json(&json!({"offset":offset})) else { unreachable!() };
        let feature = Feature::new(Properties::Object(props));
        let ctx = EvalContext::new(&feature);
        for expr in [&original, &restored] {
            assert_eq!(expr.try_evaluate(&ctx).unwrap().as_f64(), Some(expected), "offset {offset}");
        }
    }
    let ctx = EvalContext::default();
    assert_eq!(original.try_evaluate(&ctx).unwrap_err(), restored.try_evaluate(&ctx).unwrap_err());
}

#[test]
fn string_ordering_filter_plan_round_trips_through_archive() {
    let inputs = [
        json!(["all", ["in", "ftCode", 8201], [">=", "rtCode", "4021700000"], ["<", "rtCode", "4021800000"]]),
        json!(["<", "\u{1F600}", ["string", ["get", "rtCode"]]]),
    ];
    let filters: Vec<_> = inputs.iter().map(|j| Arc::new(ml_style_vm::compile_filter(j, None).unwrap())).collect();
    let plan = FilterPlan::new(&filters);
    let mut builder = ArchiveBuilder::default();
    builder.filter_plan(&plan).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap();
    let restored_plan = &restored.filter_plans[0];
    for props in [
        json!({"ftCode": 8201, "rtCode": "4021750000"}),
        json!({"ftCode": 8201, "rtCode": "4021800000"}),
        json!({"ftCode": 8201, "rtCode": "\u{E000}"}),
        json!({"ftCode": 8201, "rtCode": 4021750000u64}),
    ] {
        let Value::Object(obj) = Value::from_json(&props) else { unreachable!() };
        let f = Feature::new(Properties::Object(obj));
        let ctx = EvalContext::new(&f);
        let (mut expected, mut actual) = ([false; 2], [false; 2]);
        plan.evaluate(&ctx, &mut expected);
        restored_plan.evaluate(&ctx, &mut actual);
        assert_eq!(actual, expected, "{props}");
    }
}

#[test]
fn sparse_override_survives_archive_restore() {
    let doc = Style::parse_lenient(json!({
        "version": 8,
        "sources": {"v": {"type": "vector", "url": "tiles.json", "sparse": false}},
        "layers": []
    }));
    let mut builder = ArchiveBuilder::default();
    builder.document(&doc).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap().document.unwrap();
    let ml_style_vm::source::Source::Vector(source) = &restored.sources()[0].1 else {
        panic!("expected vector source")
    };
    assert!(!source.tile_json(Some(&json!({"sparse": true}))).sparse);
}

#[test]
fn attribution_survives_archive_restore() {
    use ml_style_vm::source::Source;
    let doc = Style::parse_lenient(json!({
        "version":8, "layers":[], "sources":{
            "tiles":{"type":"vector","url":"tiles.json","attribution":""},
            "points":{"type":"geojson","data":"points.json","attribution":"<b>©</b>"}
        }
    }));
    let mut builder = ArchiveBuilder::default();
    builder.document(&doc).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap().document.unwrap();
    let source = |name: &str| &restored.sources().iter().find(|(id, _)| id == name).unwrap().1;
    let Source::Vector(tiles) = source("tiles") else { panic!() };
    assert_eq!(tiles.tile_json(Some(&json!({"attribution":"fallback"}))).attribution.as_deref(), Some(""));
    let Source::GeoJson(points) = source("points") else { panic!() };
    assert_eq!(points.options.attribution.as_deref(), Some("<b>©</b>"));
}

#[test]
fn root_metadata_survives_archive_restore() {
    let doc = Style::parse(json!({
        "version": 8,
        "name": "Archived",
        "metadata": {"k": [1, "v"]},
        "center": [139.7, 35.6],
        "centerAltitude": 50,
        "zoom": 11.5,
        "bearing": 10,
        "pitch": 30,
        "roll": 0,
        "transition": {"duration": 250, "delay": 50},
        "font-faces": {
            "Body": "https://example.org/body.woff2",
            "JP": [{"url": "https://example.org/jp.woff2", "unicode-range": ["U+3000-30FF"]}]
        },
        "sources": {},
        "layers": []
    }))
    .unwrap();
    let restored = Style::from_archive(round_trip(doc.to_archive().unwrap())).unwrap();
    assert_eq!(restored.name(), Some("Archived"));
    assert_eq!(restored.metadata(), Some(&json!({"k": [1, "v"]})));
    assert_eq!(restored.center(), Some([139.7, 35.6]));
    assert_eq!(restored.center_altitude(), Some(50.0));
    assert_eq!(restored.zoom(), Some(11.5));
    assert_eq!(restored.bearing(), Some(10.0));
    assert_eq!(restored.pitch(), Some(30.0));
    assert_eq!(restored.roll(), Some(0.0));
    assert_eq!(restored.transition(), doc.transition());
    assert_eq!(restored.font_faces(), doc.font_faces());
}
