//! Check layer selection, order and mixed typed outputs together across dictionary changes.
#![cfg(feature = "internal-testing")]
use ml_style_vm::{
    Environment, EvalContext, Feature, GeometryType, Properties, TagTable, Value,
    plan::LayerPlan,
    style::{Layout, Paint, Property, Style, optimize},
};
use proptest::prelude::*;
use serde_json::json;
use std::sync::Arc;

fn tagged(label: &str, reverse: bool) -> Vec<Feature> {
    // Keep the tag stream fixed while reassigning the dictionary numbers.
    let mut values = vec![Value::String(label.into()), Value::String(format!("{label}!").into()), Value::Null];
    if reverse {
        values.reverse();
    }
    let table = Arc::new(TagTable::new(vec!["kind".into()], values, vec![0, 0, 0, 1, 0, 2]));
    [0..2, 2..4, 4..6, 0..0]
        .into_iter()
        .cycle()
        .take(36)
        .map(|range| Feature::new(Properties::tags(table.clone(), range)).with_geometry_type(GeometryType::LineString))
        .collect()
}

fn output(color: &Value, join: &Value) -> ([u64; 4], String) {
    let Value::Color(c) = color else { panic!("expected a color, got {color:?}") };
    (c.premultiplied_rgba().map(f64::to_bits), join.as_str().unwrap().to_owned())
}

proptest! {
    #[test]
    fn filtered_paint_and_layout_match_tree(
        label in prop_oneof![Just(String::new()),Just("東京🚃".to_owned()),".{1,8}"],
        rgba in any::<[u8;4]>(), stop in 1u8..20,
    ) {
        check(&label, rgba, stop)?;
    }
}

fn check(label: &str, rgba: [u8; 4], stop: u8) -> Result<(), TestCaseError> {
    let alias = format!("{label}!");
    let [r, g, b, a] = rgba;
    let color = format!("#{r:02x}{g:02x}{b:02x}{a:02x}");
    let layers = ["==", "!=", "has"].map(|op| {
        let filter = if op == "has" { json!(["has", "kind"]) } else { json!([op, ["get", "kind"], label]) };
        // Only top-level paint matches are compacted by optimize().
        let paint = if op == "has" {
            json!(["match", ["get", "kind"], label, color, alias, color, "blue"])
        } else {
            json!([
                "step",
                ["zoom"],
                ["case", ["has", "kind"], color, "blue"],
                stop,
                ["case", ["==", ["get", "kind"], null], "transparent", "red"]
            ])
        };
        json!({
            "id":op,"type":"line","source":"v","source-layer":"roads",
            "filter":filter,
            "layout":{"line-join":["match",["get","kind"],label,"bevel",alias,"bevel","round"]},
            "paint":{"line-color":paint}
        })
    });
    let mut doc = json!({"version":8,"sources":{"v":{"type":"vector","url":"local://tiles"}},"layers":layers});
    let original = Style::parse(doc.clone()).unwrap();
    prop_assert!(optimize(&mut doc) > 0);
    let optimized = Style::parse(doc).unwrap();
    #[cfg(feature = "archive")]
    let restored = {
        use ml_style_vm::archive::Archive;
        let bytes = optimized.to_archive().unwrap().to_bytes().unwrap();
        Style::from_archive(Archive::from_bytes(&bytes).unwrap()).unwrap()
    };
    let first = tagged(label, false);
    let other = tagged(label, true);
    let z = f64::from(stop);
    for (path, style) in [
        ("original", &original),
        ("optimized", &optimized),
        #[cfg(feature = "archive")]
        ("restored", &restored),
    ] {
        #[cfg(feature = "internal-testing")]
        let matcher = ml_style_vm::internal_testing::Matcher::new(style.layers()).unwrap();
        let plan =
            LayerPlan::new(style.layers(), [Property::Paint(Paint::LineColor), Layout::LineJoin.into()]).unwrap();
        for zoom in [z.next_down(), z, z.next_up()] {
            let env = Environment::at_zoom(zoom);
            let mut scan = plan.scan(&env);
            #[cfg(feature = "internal-testing")]
            let mut select = matcher.scan(&env);
            for features in [&first, &other, &first] {
                let mut expected = Vec::new();
                let mut indices = [Vec::new(), Vec::new(), Vec::new()];
                for (i, feature) in features.iter().enumerate() {
                    let ctx = EvalContext::from(&env).with_feature(feature);
                    for (j, layer) in original.layers().iter().enumerate() {
                        if layer.filter().unwrap().evaluate_tree(&ctx).unwrap().is_truthy() {
                            indices[j].push(i);
                            let c = layer.paint(Paint::LineColor).as_expression().unwrap().evaluate_tree(&ctx).unwrap();
                            let s =
                                layer.layout(Layout::LineJoin).as_expression().unwrap().evaluate_tree(&ctx).unwrap();
                            expected.push((i, j, output(&c, &s)));
                        }
                    }
                }
                #[cfg(feature = "internal-testing")]
                {
                    let hits = select.evaluate_many(features, |f| (&f.properties, GeometryType::LineString));
                    for (j, want) in indices.iter().enumerate() {
                        prop_assert_eq!(hits.features(j), want, "{} zoom {} layer {}", path, zoom, j);
                    }
                }
                let mut actual = Vec::new();
                scan.evaluate_many(features, |i, j, v| actual.push((i, j, output(&v[0], &v[1])))).unwrap();
                prop_assert_eq!(actual, expected, "{} zoom {}", path, zoom);
            }
        }
    }
    Ok(())
}

proptest! {
    #[test]
    fn split_join_matches_literal_replacement(
        parts in prop::collection::vec(".{0,8}", 1..6),
        delimiter in prop::sample::select(vec!["::", "駅", "🚃", "a"]),
        replacement in ".{0,5}",
    ) {
        let input = json!(["join", ["split", ["get", "kind"], delimiter], replacement]);
        let expr = ml_style_vm::compile_expression(&input, &json!({"type":"string","default":""}), None).unwrap();
        #[cfg(feature="archive")]
        let restored = {
            let bytes = expr.to_archive().unwrap().to_bytes().unwrap();
            ml_style_vm::Expression::from_archive(ml_style_vm::archive::Archive::from_bytes(&bytes).unwrap()).unwrap()
        };
        let label = parts.join(delimiter);
        let first = tagged(&label, false);
        let second = tagged(&label, true);
        for program in [
            &expr,
            #[cfg(feature="archive")]
            &restored,
        ] {
            let mut scan = program.scan();
            for feature in [&first[0], &first[1], &second[0], &second[2], &first[3], &first[0]] {
                let ctx = EvalContext::new(feature);
                let expected = expr.evaluate_tree(&ctx);
                if let Some(Value::String(text)) = feature.properties.get("kind").map(|p|p.to_value()) {
                    let want = text.replace(delimiter, &replacement);
                    prop_assert_eq!(expected.as_ref().unwrap().as_str(), Some(want.as_str()));
                }
                let result = |v: Value| v.as_str().unwrap().to_owned();
                prop_assert_eq!(scan.try_evaluate(&ctx).map(result), expected.map(result));
            }
        }
    }
}
