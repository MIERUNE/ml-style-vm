use ml_style_vm::{EvalContext, Feature, Properties, Value, compile_expression};
use serde_json::{Value as Json, json};

fn label(n: f64, options: Json) -> Json {
    compile_expression(&json!(["number-format", n, options]), &json!({"type":"string"}), None)
        .unwrap()
        .try_evaluate(&EvalContext::default())
        .unwrap()
        .to_json()
}

#[test]
fn default_and_unknown_locales_keep_us_formatting() {
    for options in [json!({}), json!({"locale":"en-US"}), json!({"locale":"zz-ZZ"})] {
        assert_eq!(label(1234.5, options), "1,234.5");
    }
}

#[test]
fn dynamic_locales_do_not_leak_between_rows() {
    let expr = compile_expression(
        &json!(["number-format", 1234567.89, {"locale": ["get", "locale"]}]),
        &json!({"type":"string"}),
        None,
    )
    .unwrap();
    for (tag, localized) in [
        ("de-DE", "1.234.567,89"),
        ("fr-FR", "1\u{202f}234\u{202f}567,89"),
        ("en-IN", "12,34,567.89"),
        ("ar-EG", "١٬٢٣٤٬٥٦٧٫٨٩"),
        ("ar-EG-u-nu-latn", "1,234,567.89"),
        ("de-DE", "1.234.567,89"),
    ] {
        let Value::Object(props) = Value::from_json(&json!({"locale":tag})) else { unreachable!() };
        let feature = Feature::new(Properties::Object(props));
        let expected = if cfg!(feature = "intl-number") { localized } else { "1,234,567.89" };
        assert_eq!(expr.try_evaluate(&EvalContext::new(&feature)).unwrap().to_json(), expected, "{tag}");
    }
}

#[cfg(feature = "intl-number")]
#[test]
fn currency_precision_and_signed_rounding() {
    assert_eq!(label(1234.5, json!({"locale":"ja-JP","currency":"JPY"})), "￥1,235");
    let euro = json!({"locale":"de-DE","currency":"eur"});
    assert_eq!(label(1234.5, euro.clone()), "1.234,50\u{a0}€");
    assert_eq!(label(-0.0, euro.clone()), "-0,00\u{a0}€");
    assert_eq!(label(-1.005, euro.clone()), "-1,01\u{a0}€");
    assert_eq!(label(1.5, json!({"locale":"de-DE","currency":"eur","max-fraction-digits":0})), "2\u{a0}€");
    assert_eq!(label(1., euro), "1,00\u{a0}€");
    assert_eq!(label(2., json!({"locale":"de-DE","min-fraction-digits":100})), format!("2,{}", "0".repeat(100)));
}

#[cfg(feature = "intl-number")]
#[test]
fn units_keep_the_original_magnitude() {
    for (unit, expected) in
        [("hour", "1,234.5 時間"), ("month", "1,234.5 か月"), ("week", "1,234.5 週間"), ("percent", "1,234.5%")]
    {
        assert_eq!(label(1234.5, json!({"locale":"ja-JP","unit":unit})), expected);
    }
    assert_eq!(label(1234.5, json!({"locale":"de-DE","unit":"kilometer-per-hour"})), "1.234,5 km/h");
}

#[cfg(feature = "archive")]
#[test]
fn archived_constant_and_dynamic_numbers_use_the_same_locale() {
    use ml_style_vm::archive::{Archive, ArchiveBuilder};
    use std::sync::Arc;
    let mut builder = ArchiveBuilder::default();
    for n in [json!(1234.5), json!(["get", "n"])] {
        let expr =
            compile_expression(&json!(["number-format", n, {"locale":"de-DE"}]), &json!({"type":"string"}), None)
                .unwrap();
        builder.expression(&Arc::new(expr)).unwrap();
    }
    let bytes = builder.finish().to_bytes().unwrap();
    let restored = Archive::from_bytes(&bytes).unwrap().restore().unwrap();
    let Value::Object(props) = Value::from_json(&json!({"n":1234.5})) else { unreachable!() };
    let feature = Feature::new(Properties::Object(props));
    let expected = if cfg!(feature = "intl-number") { "1.234,5" } else { "1,234.5" };
    for expr in &restored.expressions[..2] {
        assert_eq!(expr.try_evaluate(&EvalContext::new(&feature)).unwrap().to_json(), expected);
    }
}
