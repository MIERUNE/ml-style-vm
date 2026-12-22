use ml_style_vm::{EvalContext, Feature, Properties, Value, compile_expression};
use serde_json::{Value as Json, json};
use std::sync::Arc;

#[test]
fn literal_collator_is_shared_and_preserves_options() {
    let expr =
        compile_expression(&json!(["collator", {"locale":"en-GB", "case-sensitive":true}]), &Json::Null, None).unwrap();
    let ctx = EvalContext::default();
    let Value::Collator(a) = expr.try_evaluate(&ctx).unwrap() else { panic!() };
    let Value::Collator(b) = expr.try_evaluate(&ctx).unwrap() else { panic!() };
    assert!(Arc::ptr_eq(&a, &b));
    assert!(a.case_sensitive && !a.diacritic_sensitive);
    assert_eq!(a.resolved_locale(), "en-GB");
}

#[test]
fn dynamic_collator_reads_each_feature() {
    let expr = compile_expression(
        &json!(["collator", {"locale":["get","locale"], "case-sensitive":["get","flag"]}]),
        &Json::Null,
        None,
    )
    .unwrap();
    assert!(!expr.is_feature_constant());
    for (flag, name) in [(false, "en-GB"), (true, "en-US")] {
        let Value::Object(props) = Value::from_json(&json!({"locale": name,"flag":flag})) else { unreachable!() };
        let f = Feature::new(Properties::Object(props));
        let ctx = EvalContext::default().with_feature(&f);
        let Value::Collator(c) = expr.try_evaluate(&ctx).unwrap() else { panic!() };
        assert_eq!(c.case_sensitive, flag);
        assert_eq!(c.resolved_locale(), name);
    }
}

#[cfg(feature = "intl-collator")]
#[test]
fn locale_and_sensitivity_follow_dynamic_inputs() {
    let options = json!(["collator", {
        "locale": ["get", "locale"],
        "case-sensitive": ["get", "case"],
        "diacritic-sensitive": ["get", "accent"]
    }]);
    let resolved = compile_expression(&json!(["resolved-locale", options]), &Json::Null, None).unwrap();
    let equal =
        compile_expression(&json!(["==", ["get", "left"], ["get", "right"], options]), &Json::Null, None).unwrap();
    // Intl.Collator with usage "search", in base, accent, case and variant order.
    for (tag, name, left, right, expected) in [
        ("ja-JP", "ja", "は", "ば", [true, false, true, false]),
        ("ja-JP", "ja", "は", "ハ", [true, true, true, false]),
        ("tr-TR", "tr", "I", "i", [false; 4]),
        ("tr-TR", "tr", "I", "ı", [true, true, false, false]),
        ("fr-FR", "fr", "é", "E", [true, false, false, false]),
        ("fr-CA", "fr-CA", "I", "i", [true, true, false, false]),
    ] {
        for (i, result) in expected.into_iter().enumerate() {
            let Value::Object(props) = Value::from_json(&json!({
                "locale": tag, "case": i >= 2, "accent": i % 2 != 0, "left": left, "right": right
            })) else {
                unreachable!()
            };
            let f = Feature::new(Properties::Object(props));
            let ctx = EvalContext::default().with_feature(&f);
            assert_eq!(resolved.try_evaluate(&ctx).unwrap().to_json(), json!(name));
            assert_eq!(equal.try_evaluate(&ctx).unwrap().to_json(), json!(result), "{tag} {left} {right} {i}");
        }
    }
}

#[cfg(feature = "intl-collator")]
#[test]
fn changing_only_locale_changes_ascii_comparison() {
    let mut c = ml_style_vm::Collator::default();
    for (tag, equal) in [("tr", false), ("fr", true), ("tr", false), ("invalid tag", true)] {
        c.locale = Some(tag.into());
        for _ in 0..2 {
            assert_eq!(c.compare("I", "i").is_eq(), equal);
        }
    }
}
