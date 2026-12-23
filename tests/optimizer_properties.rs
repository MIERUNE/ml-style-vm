//! Check the JSON rewriter through the public compiler and evaluator.
use ml_style_vm::{
    Feature, Properties, Value,
    style::{Style, optimize},
};
use proptest::prelude::*;
use serde_json::json;

proptest! {
    #[test]
    fn optimized_paint_round_trips(
        labels in prop::collection::vec(0u8..4, 2..20),
        string_keys in any::<bool>(),
        negative in any::<bool>(),
        n in 1u16..1024,
    ) {
        check(&labels, string_keys, negative, n)?;
    }
}

fn check(labels: &[u8], string_keys: bool, negative: bool, n: u16) -> Result<(), proptest::test_runner::TestCaseError> {
    let key = |i: usize| if string_keys { json!(i.to_string()) } else { json!(i) };
    let mut arms = vec![json!("match"), json!(["get", "v"])];
    for (i, &v) in labels.iter().enumerate() {
        arms.push(if i % 2 == 0 { json!([key(i), key(i + labels.len())]) } else { key(i) });
        arms.push(if negative && v == 0 { json!(-0.0) } else { json!(v) });
    }
    arms.push(json!(0));
    let mut style = json!({"version":8,"layers":[
      {"id":"line","type":"line","layout":{"line-cap":"round"},"paint":{
        "line-width":arms,"line-offset":["-",n,n],"line-opacity":["/",1,n],
        "line-color":["match",["get","v"],key(0),"red",key(1),"red","blue"]}},
      {"id":"copy","ref":"line","paint":{"line-width":arms,"line-offset":["*",n,2]}},
      {"id":"fill","type":"fill","paint":{"fill-antialias":["==",n,1]}},
      {"id":"label","type":"symbol","layout":{"icon-offset":[0,0]}}
    ]});
    let original = style.clone();
    prop_assert!(optimize(&mut style) > 0);
    let once = style.clone();
    prop_assert_eq!(optimize(&mut style), 0);
    prop_assert_eq!(&once, &style);
    let before = Style::parse_lenient(original);
    // A real consumer may read the serialized document in a fresh process.
    let after = Style::parse_lenient(
        serde_json::from_slice::<serde_json::Value>(&serde_json::to_vec(&style).unwrap()).unwrap(),
    );
    prop_assert_eq!(before.layers().len(), 4);
    prop_assert_eq!(after.layers().len(), 4);
    let features = (0..=2 * labels.len())
        .map(|i| json!({"v":key(i)}))
        .chain([json!({}), json!({"v":null}), json!({"v":true}), json!({"v":-0.0})])
        .map(|obj| {
            let Value::Object(props) = Value::from_json(&obj) else { unreachable!() };
            Feature::new(Properties::Object(props))
        })
        .collect::<Vec<_>>();
    for (a, b) in before.layers().iter().zip(after.layers()) {
        prop_assert!(!a.has_uncompiled_inputs() && !b.has_uncompiled_inputs());
        prop_assert_eq!(
            (a.id(), a.layout_group_index(), a.layout_zoom_group_index()),
            (b.id(), b.layout_group_index(), b.layout_zoom_group_index())
        );
        prop_assert_eq!(
            a.layout_properties().declarations().collect::<Vec<_>>(),
            b.layout_properties().declarations().collect::<Vec<_>>()
        );
        prop_assert_eq!(
            a.paint_properties().declarations().collect::<Vec<_>>(),
            b.paint_properties().declarations().collect::<Vec<_>>()
        );
        for (name, _) in a.paint_properties().declarations() {
            for f in &features {
                let x = a.paint(name).evaluate(&ml_style_vm::EvalContext::at_zoom(12.5).with_feature(f));
                let y = b.paint(name).evaluate(&ml_style_vm::EvalContext::at_zoom(12.5).with_feature(f));
                prop_assert_eq!(x.as_f64().map(f64::to_bits), y.as_f64().map(f64::to_bits));
                prop_assert_eq!(x.to_json(), y.to_json());
            }
        }
    }
    Ok(())
}
