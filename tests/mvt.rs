#[path = "../benches/support/mvt.rs"]
mod mvt;
#[path = "../benches/support/worker_mvt.rs"]
mod worker_mvt;

use ml_style_vm::GeometryType;
use ml_style_vm::{EvalContext, Feature, Properties, TagRange, TagTable, Value, compile_expression};
use serde_json::json;
use std::sync::Arc;

// A line with one tag and a point with no tags share the same dictionary.
const TILE: &[u8] = &[
    0x1a, 27, 0x0a, 1, b'r', 0x12, 8, 0x08, 7, 0x12, 2, 0, 0, 0x18, 2, 0x12, 2, 0x18, 1, 0x1a, 1, b'k', 0x22, 3, 0x0a,
    1, b'v', 0x78, 2,
];

#[test]
fn mvt_benchmark_keeps_ids_types_and_per_feature_tag_ranges() {
    let input = mvt::Input::decode(TILE, "source".into(), 14.);
    assert_eq!(input.source, "source");
    assert_eq!(input.zoom, 14.);
    let rows = &input.layers["r"];
    assert_eq!(rows[0].id.as_ref().and_then(Value::as_f64), Some(7.));
    assert_eq!(rows[0].geometry_type, Some(GeometryType::LineString));
    assert_eq!(rows[1].geometry_type, Some(GeometryType::Point));
    assert!(rows[1].id.is_none());
    let (Properties::Tags(a), Properties::Tags(b)) = (&rows[0].properties, &rows[1].properties) else {
        panic!("lost tag ranges")
    };
    assert!(Arc::ptr_eq(a.table(), b.table()));
    assert_eq!(a.pairs().next(), Some((0, 0)));
    assert_eq!(b.pairs().len(), 0);
    assert_eq!(a.table().value(0).unwrap().as_str(), Some("v"));
}

// Features precede the layer name. The line's geometry precedes its type,
// and a point with no ID follows. The second layer is outside the style.
const GEOMETRY_TILE: &[u8] = &[
    0x1a, 43, 0x12, 16, 8, 7, 0x12, 2, 0, 0, 0x22, 6, 9, 0, 0, 10, 6, 4, 0x18, 2, 0x12, 7, 0x18, 1, 0x22, 3, 9, 2, 4,
    0x0a, 1, b'r', 0x1a, 1, b'k', 0x22, 3, 0x0a, 1, b'v', 0x28, 128, 16, 0x78, 2, 0x1a, 5, 0x0a, 1, b'x', 0x78, 2,
];

#[test]
fn shared_decode_preserves_tag_ranges_and_indexes_only_the_packed_geometry_fields() {
    let bytes = GEOMETRY_TILE;
    let mut calls = 0;
    let shared = worker_mvt::decode(bytes, &[("r", 17)].into(), |slot, extent, spans, rows| {
        calls += 1;
        assert_eq!((slot, extent), (17, 2048));
        assert_eq!(spans, [[10, 18, 2], [24, 29, 1]]);
        assert!(worker_mvt::attributes(rows, false).dictionary.is_empty());
        let extra = worker_mvt::attributes(rows, true);
        assert_eq!(extra.dictionary, br#"[["k"],["v"]]"#);
        assert_eq!(extra.tags, [3, 5, 5, 0, 0]);
        assert_eq!(extra.numbers[0], 7.);
        assert!(extra.numbers[1].is_nan());
    });
    assert_eq!(calls, 1);
    assert_eq!(shared.layers.len(), 1);
    let original = mvt::Input::decode(bytes, shared.source.clone(), shared.zoom);
    assert_eq!(shared.layers["r"].len(), 2);
    for (a, b) in shared.layers["r"].iter().zip(&original.layers["r"]) {
        assert_eq!(a.id.as_ref().and_then(Value::as_f64), b.id.as_ref().and_then(Value::as_f64));
        assert_eq!(a.geometry_type, b.geometry_type);
        let (Properties::Tags(a), Properties::Tags(b)) = (&a.properties, &b.properties) else {
            panic!("lost tag ranges")
        };
        assert!(a.pairs().eq(b.pairs()));
        assert_eq!(a.table().key(0), Some("k"));
        assert_eq!(a.table().value(0).unwrap().as_str(), Some("v"));
    }
}

#[test]
fn clip_keys_enable_attributes_for_fixed_layouts_without_losing_numeric_bits() {
    let table = Arc::new(TagTable::new(
        vec!["geojsonvt_clip_start".into(), "geojsonvt_clip_end".into(), "bridge".into()],
        vec![Value::Number(-0.), Value::Number(0.75), Value::Bool(true), Value::Number(f64::NAN)],
        vec![0, 0, 1, 1, 2, 2, 2, 3],
    ));
    let mut first = Feature::new(Properties::tags(table.clone(), 0..6));
    first.id = Some(Value::Number(0.));
    let second = Feature::new(Properties::tags(table, 6..8));
    let extra = worker_mvt::attributes(&[first, second], false);
    assert_eq!(extra.dictionary, br#"[["geojsonvt_clip_start","geojsonvt_clip_end","bridge"],[null,null,true,null]]"#);
    assert_eq!(extra.tags, [3, 9, 11, 0, 0, 1, 1, 2, 2, 2, 3]);
    assert_eq!(extra.numbers[0].to_bits(), (-0.0f64).to_bits());
    assert_eq!(extra.numbers[1], 0.75);
    assert!(extra.numbers[2].is_nan());
    assert_eq!(extra.numbers[3], 0.);
    assert!(extra.numbers[4].is_nan());
    assert!(worker_mvt::attributes(&[], true).tags.is_empty());
}

#[test]
fn shared_decode_handles_skipped_layers_unknown_fields_and_default_extent() {
    let mut bytes = TILE.to_vec();
    // An unknown tile field precedes a layer with no explicit extent.
    bytes.extend([0x08, 7, 0x1a, 14, 0x0a, 1, b's', 0x12, 7, 0x18, 1, 0x22, 3, 9, 2, 4, 0x78, 2]);
    let shared = worker_mvt::decode(&bytes, &[("s", 3)].into(), |slot, extent, spans, _| {
        assert_eq!((slot, extent), (3, 4096));
        assert_eq!(spans, [[40, 45, 1]]);
    });
    assert_eq!(shared.layers["s"].len(), 1);
}

#[test]
fn shared_decode_skips_features_in_unselected_layers() {
    let empty = worker_mvt::decode(TILE, &[("x", 0)].into(), |_, _, _, _| panic!("unexpected layer"));
    assert!(empty.layers.is_empty());
}

#[test]
#[should_panic(expected = "Truncated MVT message")]
fn shared_decode_bounds_geometry_by_its_own_row() {
    let mut bytes = GEOMETRY_TILE.to_vec();
    bytes[11] = 9; // The enclosing layer is long enough, the row is not.
    worker_mvt::decode(&bytes, &[("r", 0)].into(), |_, _, _, _| {});
}

#[test]
#[should_panic(expected = "Invalid MVT tags")]
fn shared_decode_validates_selected_row_tags() {
    let mut bytes = GEOMETRY_TILE.to_vec();
    bytes[9] = 1;
    worker_mvt::decode(&bytes, &[("r", 0)].into(), |_, _, _, _| {});
}

#[test]
#[should_panic(expected = "Missing MVT geometry")]
fn shared_decode_rejects_a_selected_row_without_geometry() {
    worker_mvt::decode(TILE, &[("r", 0)].into(), |_, _, _, _| {});
}

#[test]
fn invalid_tag_ranges_behave_like_empty_properties() {
    let table = Arc::new(TagTable::new(vec!["k".into()], vec![Value::Number(7.)], vec![0, 0]));
    let expr = compile_expression(&json!(["number", ["get", "k"], 42]), &json!({"type":"number"}), None).unwrap();
    for (start, end) in [(2, 1), (0, 3), (3, 3), (0, u32::MAX), (2, 2)] {
        let properties = Properties::tags(table.clone(), start..end);
        assert!(properties.get("k").is_none());
        assert!(!properties.contains_key("k"));
        assert!(properties.to_object().is_empty());
        let feature = Feature::new(properties);
        let ctx = EvalContext::default().with_feature(&feature);
        assert_eq!(expr.try_evaluate(&ctx).unwrap().as_f64(), Some(42.));
    }
}

#[test]
fn tag_lookup_and_object_use_the_last_complete_valid_pair() {
    let table = Arc::new(TagTable::new(
        vec!["k".into(), "k".into()],
        vec![Value::Number(1.), Value::Number(2.)],
        vec![0, 0, 1, 1, 0, 9, 8, 0, 0],
    ));
    let properties = Properties::tags(table, 0..9);
    assert_eq!(properties.get("k").and_then(ml_style_vm::PropertyRef::as_f64), Some(2.));
    let object = properties.to_object();
    assert_eq!(object.len(), 1);
    assert_eq!(object["k"].as_f64(), Some(2.));
}

#[test]
#[should_panic(expected = "Invalid MVT tags")]
fn mvt_benchmark_rejects_out_of_range_keys() {
    let mut invalid = TILE.to_vec();
    invalid[11] = 1;
    mvt::Input::decode(&invalid, "source".into(), 14.);
}

#[test]
fn compact_dictionary_keeps_scalar_types_and_borrowed_text() {
    use ml_style_vm::{PropertyRef, TagValue};
    let text: Arc<str> = "東京".into();
    let table = TagTable::from_tags(
        ["text", "zero", "flag", "empty", "nan"].into_iter().map(Arc::from).collect(),
        vec![
            TagValue::String(text.clone()),
            TagValue::Number(-0.),
            TagValue::Bool(true),
            TagValue::Null,
            TagValue::Number(f64::NAN),
        ],
        vec![0, 0, 1, 1, 2, 2, 3, 3, 4, 4],
    );
    let tags = Properties::tags(Arc::new(table), 0..10);
    let object = Properties::Object(tags.to_object());
    for props in [&tags, &object] {
        let Some(PropertyRef::String(s)) = props.get("text") else { panic!() };
        assert!(Arc::ptr_eq(&s.to_shared(), &text));
        assert_eq!(props.get("zero").unwrap().as_f64().unwrap().to_bits(), (-0.0_f64).to_bits());
        assert!(matches!(props.get("flag"), Some(PropertyRef::Bool(true))));
        assert!(matches!(props.get("empty"), Some(PropertyRef::Null)));
        assert!(props.get("missing").is_none());
        assert!(props.get("nan").unwrap().as_f64().unwrap().is_nan());
    }
}

#[test]
fn arbitrary_dictionary_values_keep_their_type() {
    let array = Value::from_json(&json!([1, "two"]));
    let table = TagTable::new(vec!["a".into()], vec![array.clone()], vec![0, 0]);
    let props = Properties::tags(Arc::new(table), 0..2);
    let val = props.get("a").unwrap().to_value();
    assert!(val.strict_eq(&array));
    assert!(props.to_object().get("a").unwrap().strict_eq(&array));
}

#[test]
fn borrowed_property_text_can_outlive_its_input_only_after_conversion() {
    use ml_style_vm::PropertyRef;
    let owned = {
        let input = String::from("水路");
        let value = PropertyRef::from(input.as_str());
        assert!(std::ptr::eq(value.as_str().unwrap(), input.as_str()));
        assert_eq!(value.to_js_string(), input);
        value.to_value()
    };
    assert_eq!(owned.as_str(), Some("水路"));
}

#[test]
fn dictionary_iteration_preserves_raw_indices_and_feature_lookup_rules() {
    let table = Arc::new(TagTable::new(
        vec!["a".into(), "a".into()],
        vec![Value::Null, Value::Number(3.)],
        vec![99, 0, 0, 1, 1, 1, 9, 8, 0, 0],
    ));
    assert_eq!(table.keys().collect::<Vec<_>>(), ["a", "a"]);
    assert_eq!(table.values().nth(1).unwrap().as_f64(), Some(3.));
    assert!(table.key(8).is_none());
    assert!(table.value(9).is_none());
    let start = 4;
    for bounds in [0..11, start..1, 10..10] {
        assert_eq!(TagRange::new(table.clone(), bounds).pairs().len(), 0);
    }
    let range = TagRange::new(table.clone(), 1..10);
    let pairs = range.pairs();
    assert_eq!(pairs.clone().next_back(), Some((8, 0)));
    assert_eq!(pairs.collect::<Vec<_>>(), [(0, 0), (1, 1), (1, 9), (8, 0)]);
    let props = Properties::tags(table, 1..10);
    assert_eq!(props.get("a").unwrap().as_f64(), Some(3.));
}
