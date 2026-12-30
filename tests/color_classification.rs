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

#[test]
fn theme_changes_reuse_indices_and_follow_the_evaluation_context() {
    use ml_style_vm::{GlobalState, style::LayerEditor};

    for rule in [
        json!(["match", ["id"], [1, 2], ["global-state", "low"], 3, "blue", ["global-state", "high"]]),
        json!(["step", ["id"], ["global-state", "low"], 3, ["global-state", "high"]]),
    ] {
        let mut editor = LayerEditor::new(&json!({"version":8,"state":{
            "low":{"default":"red"}, "high":{"default":"lime"}
        },"layers":[{"id":"p","type":"fill","source":"s","paint":{"fill-color":rule}}]}))
        .unwrap();
        let old = editor.layers()[0].paint(Paint::FillColor).color_classification().unwrap();
        editor.set_state_default("low", "purple").unwrap();
        let prop = editor.layers()[0].paint(Paint::FillColor);
        let next = prop.color_classification().unwrap();
        assert!(old.same_classes(&next));
        assert_ne!(old.palette()[0], next.palette()[0]);
        for raw in [
            json!({}),
            json!({"low":null,"high":"#0055ee"}),
            json!({"low":[1,2,3,0.5],"high":"bad"}),
            json!({"low":42}),
        ] {
            let state = GlobalState::from_values(&raw).unwrap();
            let themed = prop.color_classification_with_state(&state).unwrap();
            assert!(old.same_classes(&themed));
            for id in [Value::Number(2.), Value::Number(3.), Value::Number(4.), Value::Null, Value::from("2")] {
                let feature = Feature::default().with_id(id);
                let ctx = EvalContext::new(&feature).with_global_state(state.clone());
                let expected = prop.evaluate(&ctx);
                assert_eq!(
                    themed.palette()[old.classify(&feature)].premultiplied_rgba(),
                    expected.as_color().unwrap().premultiplied_rgba(),
                    "{raw} {feature:?}"
                );
            }
        }
    }
}

#[test]
fn palette_rejects_other_inputs_even_in_an_inactive_branch() {
    let prop = color(json!([
        "match",
        ["id"],
        1,
        ["case", ["boolean", ["global-state", "night"], false], ["get", "alt"], "red"],
        "blue"
    ]));
    assert!(prop.color_classification().is_none());
}

#[test]
fn bound_palette_ignores_runtime_overrides() {
    use ml_style_vm::{GlobalState, compile_property_expression};

    let bound = GlobalState::from_values(&json!({"ink":"red"})).unwrap();
    let runtime = GlobalState::from_values(&json!({"ink":"blue"})).unwrap();
    let expr = compile_property_expression(
        &json!(["match", ["id"], 1, ["global-state", "ink"], "lime"]),
        &json!({"type":"color","property-type":"data-driven","default":"black"}),
        Some(&bound),
    )
    .unwrap();
    let prop = PropertyValue::from(expr);
    let classes = prop.color_classification_with_state(&runtime).unwrap();
    let feature = Feature::default().with_id(Value::Number(1.));
    let ctx = EvalContext::new(&feature).with_global_state(runtime);
    let actual = classes.palette()[classes.classify(&feature)].premultiplied_rgba();
    assert_eq!(actual, [1., 0., 0., 1.]);
    assert_eq!(actual, prop.evaluate(&ctx).as_color().unwrap().premultiplied_rgba());
}
