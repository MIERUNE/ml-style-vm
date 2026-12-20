//! With --features internal-verify-vm, every compiled evaluation is checked against the tree evaluator.
use ml_style_vm::{EvalContext, Feature, Object, Value, compile_expression};
#[allow(unused_imports)]
use std::sync::Arc;
use serde_json::json;
fn main() {
    let num = json!({"type":"number","expression":{"interpolated":true,"parameters":["zoom","feature","feature-state"]},"property-type":"data-driven"});
    let col = json!({"type":"color","expression":{"interpolated":true,"parameters":["zoom","feature","feature-state"]},"property-type":"data-driven"});
    let s = |k: &str| json!(["feature-state", k]);
    let exprs = [
        (&num, json!(["case", ["boolean", s("v"), false], 1, 0.5])),
        (&num, json!(["case", ["to-boolean", s("v")], 1, 0.5])),
        (&num, json!(["number", s("v"), 7])),
        (&num, json!(["to-number", s("v"), 3])),
        (&num, json!(["case", ["==", s("v"), "a"], 1, ["==", s("v"), 1], 2, ["!=", s("v"), null], 3, 4])),
        (&num, json!(["match", ["to-string", s("v")], "a", 1, "1", 2, "true", 3, 4])),
        (&num, json!(["coalesce", ["number", s("v")], ["get", "n"], 9])),
        (&num, json!(["interpolate", ["linear"], ["zoom"], 5, ["number", s("v"), 0], 10, ["*", 2, ["number", s("w"), 1]]])),
        (&num, json!(["+", ["number", s("v"), 0], ["number", ["get", "n"], 0]])),
        (&num, json!(["case", ["boolean", s("v"), false], ["get", "n"], ["boolean", s("w"), false], 5, -1])),
        (&num, json!(["case", [">", ["number", s("v"), 0], ["number", ["get", "n"], 0]], 1, 0])),
        (&num, json!(["case", ["==", s("v"), ["get", "c"]], 1, 0])),
        (&col, json!(["case", ["boolean", s("v"), false], "red", ["match", ["get", "c"], "a", "blue", "green"]])),
        (&col, json!(["to-color", s("v"), "black"])),
    ];
    let values = [json!(null), json!(true), json!(false), json!(0), json!(-0.0), json!(1), json!(2.5), json!("1"), json!(""), json!("a"), json!("red"), json!([1, 2]), json!({"a": 1})];
    let features: Vec<Feature> = [json!({"n": 3, "c": "a"}), json!({"n": "4", "c": "b"}), json!({})].iter().map(|p| { let Value::Object(o) = Value::from_json(p) else { unreachable!() }; Feature::new(ml_style_vm::Properties::Object(o)) }).collect();
    let mut checked = 0;
    for (spec, e) in &exprs {
        let x = compile_expression(e, spec, None).unwrap();
        println!("{:?} {e}", x.explain().execution);
        for f in &features {
            for z in [4.0, 7.5, 12.0] {
                for v in values.iter().map(Some).chain([None]) {
                    for w in values.iter().map(Some).chain([None]).step_by(4) {
                        let mut st = Object::new();
                        if let Some(v) = v { st.insert("v".into(), Value::from_json(v)); }
                        if let Some(w) = w { st.insert("w".into(), Value::from_json(w)); }
                        let mut ctx = EvalContext::at_zoom(z).with_feature(f);
                        ctx.set_feature_state(&st);
                        let _ = x.try_evaluate(&ctx);
                        let mut none = EvalContext::at_zoom(z).with_feature(f);
                        none.set_feature_state(None);
                        let _ = x.try_evaluate(&none);
                        checked += 2;
                    }
                }
            }
        }
    }
    println!("checked {checked} evaluations of {} expressions", exprs.len());
}
