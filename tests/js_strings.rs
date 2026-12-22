//! Case mapping follows ECMAScript `String.prototype.toLowerCase` and `toUpperCase`, which use
//! the full Unicode mappings. Expressions read a feature property so that no constant is folded
//! at compile time.
use ml_style_vm::{EvalContext, Feature, Properties, Value, compile_expression};
use serde_json::json;

// Generated with ECMAScript: input, toLowerCase(), toUpperCase().
const CASES: &[(&str, &str, &str)] = &[
    ("ÀÉÎ", "àéî", "ÀÉÎ"),
    ("ÅNGSTRÖM", "ångström", "ÅNGSTRÖM"),
    ("Σ", "σ", "Σ"),
    ("ΟΣ", "ος", "ΟΣ"),
    ("İ", "i\u{307}", "İ"),
    ("ǅ", "ǆ", "Ǆ"),
    ("straße", "straße", "STRASSE"),
    ("ﬁ", "ﬁ", "FI"),
];

fn feature(value: &str) -> Feature {
    let object: ml_style_vm::Object = [("v".into(), Value::from(value))].into_iter().collect();
    Feature::new(Properties::Object(object.into()))
}

#[test]
fn case_mapping_matches_ecmascript_beyond_ascii() {
    let spec = json!({"type": "string"});
    let downcase = compile_expression(&json!(["downcase", ["get", "v"]]), &spec, None).unwrap();
    let upcase = compile_expression(&json!(["upcase", ["get", "v"]]), &spec, None).unwrap();
    for &(input, lower, upper) in CASES {
        let f = feature(input);
        let ctx = EvalContext::default().with_feature(&f);
        for (name, expr, expected) in [("downcase", &downcase, lower), ("upcase", &upcase, upper)] {
            assert_eq!(expr.try_evaluate(&ctx).unwrap().as_str(), Some(expected), "{name} {input:?}");
            #[cfg(feature = "internal-testing")]
            assert_eq!(expr.evaluate_tree(&ctx).unwrap().as_str(), Some(expected), "tree {name} {input:?}");
        }
    }
}
