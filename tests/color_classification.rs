use ml_style_vm::{
    EvalContext, Feature, Properties, PropertyValue, TagTable, Value,
    style::{CompiledLayers, Paint},
};
use serde_json::{Value as J, json};
use std::sync::Arc;

fn color(expr: J) -> PropertyValue {
    let (layers, errors) =
        CompiledLayers::compile(&json!({"layers":[{"id":"p","type":"fill","source":"s","paint":{"fill-color":expr}}]}));
    assert!(errors.is_empty(), "{errors:?}");
    layers[0].paint(Paint::FillColor).clone()
}

#[test]
fn classification_matches_effective_colors() {
    for expr in [
        json!(["match", ["id"], [2, 4], "red", 5, "blue", "yellow"]),
        json!(["match", ["get", "x"], ["a", "b"], "red", "c", "green", "blue"]),
        json!(["step", ["get", "x"], "red", 2, "green", 4, "rgba(0,0,255,0.5)"]),
    ] {
        let prop = color(expr.clone());
        let classes = prop.color_classification().unwrap_or_else(|| panic!("{expr}: {prop:?}"));
        for value in [
            Value::Null,
            Value::Number(f64::NAN),
            Value::Number(-1.),
            Value::Number(1.999),
            Value::Number(2.),
            Value::Number(4.),
            Value::Number(5.),
            Value::from("a"),
            Value::from("b"),
            Value::from("c"),
            Value::from("2"),
        ] {
            let table = Arc::new(TagTable::new(vec!["x".into()], vec![value.clone()], vec![0, 0]));
            let mut f = Feature::new(Properties::tags(table, 0..2));
            f.id = Some(value);
            for feature in [&f, &Feature::default()] {
                let expected = prop.evaluate(&EvalContext::at_zoom(1.).with_feature(feature));
                assert_eq!(
                    classes.palette()[classes.classify(feature)].premultiplied_rgba(),
                    expected.as_color().unwrap().premultiplied_rgba(),
                    "{expr} {feature:?}"
                );
            }
        }
    }
}

#[test]
fn palette_changes_preserve_classes_but_new_rules_do_not() {
    let classify = |e| color(e).color_classification().unwrap();
    let a = classify(json!(["match", ["get", "x"], [1, 2], "red", 3, "red", "red"]));
    let b = classify(json!(["match", ["get", "x"], [2, 1], "blue", 3, "yellow", "black"]));
    assert!(a.same_classes(&b));
    assert_eq!(a.palette().len(), 3);
    for input in [json!(["id"]), json!(["get", "y"])] {
        assert!(!a.same_classes(&classify(json!(["match", input, [1, 2], "red", 3, "red", "red"]))));
    }
    assert!(!a.same_classes(&classify(json!(["match", ["get", "x"], 1, "red", [2, 3], "red", "red"]))));
    let step = |n, c: &str| classify(json!(["step", ["get", "x"], "red", n, c]));
    assert!(step(4, "red").same_classes(&step(4, "blue")));
    assert!(!step(4, "red").same_classes(&step(5, "red")));
    for e in [
        json!(["interpolate", ["linear"], ["get", "x"], 0, "red", 1, "blue"]),
        json!(["step", ["number", ["get", "x"], 3], "red", 2, "blue"]),
        json!(["match", ["get", "x"], 1, ["get", "color"], "red"]),
    ] {
        assert!(color(e).color_classification().is_none());
    }
}
