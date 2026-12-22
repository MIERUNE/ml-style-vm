//! Number parsing and formatting follow ECMAScript `Number(string)` and `String(number)`.
//! Expressions read a feature property so that no constant is folded at compile time.
use ml_style_vm::{EvalContext, Feature, Properties, Value, compile_expression};
use serde_json::json;

// Generated with ECMAScript Number(string). NaN means the conversion fails.
const STRING_TO_NUMBER: &[(&str, f64)] = &[
    ("", 0.0),
    (" ", 0.0),
    ("0", 0.0),
    ("-0", -0.0),
    ("+0", 0.0),
    ("1", 1.0),
    ("-1", -1.0),
    ("+1", 1.0),
    ("1.", 1.0),
    (".5", 0.5),
    ("-.5", -0.5),
    ("+.5", 0.5),
    ("1e3", 1000.0),
    ("1E3", 1000.0),
    ("1e+3", 1000.0),
    ("1e-3", 0.001),
    ("1e", f64::NAN),
    ("e3", f64::NAN),
    (".", f64::NAN),
    ("-", f64::NAN),
    ("+", f64::NAN),
    ("--1", f64::NAN),
    ("1_000", f64::NAN),
    ("1,5", f64::NAN),
    ("0.1", 0.1),
    ("007", 7.0),
    ("1e400", f64::INFINITY),
    ("-1e400", f64::NEG_INFINITY),
    ("1e-400", 0.0),
    ("Infinity", f64::INFINITY),
    ("+Infinity", f64::INFINITY),
    ("-Infinity", f64::NEG_INFINITY),
    ("infinity", f64::NAN),
    ("inf", f64::NAN),
    ("NaN", f64::NAN),
    ("nan", f64::NAN),
    ("0x10", 16.0),
    ("0X1f", 31.0),
    ("0x", f64::NAN),
    ("0xg", f64::NAN),
    ("0x+1", f64::NAN),
    ("0x-1", f64::NAN),
    ("-0x1", f64::NAN),
    (" 0x1F ", 31.0),
    ("0b101", 5.0),
    ("0B11", 3.0),
    ("0b2", f64::NAN),
    ("0b+1", f64::NAN),
    ("0o17", 15.0),
    ("0O7", 7.0),
    ("0o8", f64::NAN),
    ("0o+7", f64::NAN),
    ("0x1fffffffffffff", 9007199254740991.0),
    ("0x20000000000001", 9007199254740992.0),
    ("0x10000000000000000", 18446744073709551616.0),
    ("0x10000000000000800", 18446744073709551616.0),
    ("0x10000000000000801", 18446744073709555712.0),
    ("0x10000000000001800", 18446744073709559808.0),
    ("\u{9}1\u{a}", 1.0),
    ("\u{b}1\u{c}", 1.0),
    ("\u{a0}1\u{a0}", 1.0),
    ("\u{1680}1", 1.0),
    ("\u{2000}1", 1.0),
    ("\u{200a}1", 1.0),
    ("\u{2028}1\u{2029}", 1.0),
    ("\u{202f}1", 1.0),
    ("\u{205f}1", 1.0),
    ("\u{3000}1", 1.0),
    ("\u{feff}1", 1.0),
    ("\u{85}1", f64::NAN),
    ("1\u{85}", f64::NAN),
    ("\u{180e}1", f64::NAN),
    ("\u{200b}1", f64::NAN),
    ("1 2", f64::NAN),
    ("12px", f64::NAN),
    ("1.5.5", f64::NAN),
    ("9007199254740993", 9007199254740992.0),
    ("4.35", 4.35),
    ("0.000001", 0.000001),
    ("1e21", 1e21),
];

// Generated with ECMAScript String(number).
const NUMBER_TO_STRING: &[(f64, &str)] = &[
    (0.0, "0"),
    (-0.0, "0"),
    (1.0, "1"),
    (-1.0, "-1"),
    (0.1, "0.1"),
    (0.2, "0.2"),
    (0.30000000000000004, "0.30000000000000004"),
    (0.3333333333333333, "0.3333333333333333"),
    (0.6666666666666666, "0.6666666666666666"),
    (123.456, "123.456"),
    (-123.456, "-123.456"),
    (100.0, "100"),
    (1000000.0, "1000000"),
    (0.0000015, "0.0000015"),
    (0.000001, "0.000001"),
    (0.000001, "0.000001"),
    (1e-7, "1e-7"),
    (1.2345e-7, "1.2345e-7"),
    (100000000000000000000.0, "100000000000000000000"),
    (123456789012345683968.0, "123456789012345680000"),
    (999999999999999868928.0, "999999999999999900000"),
    (1e21, "1e+21"),
    (1.5e21, "1.5e+21"),
    (-1e21, "-1e+21"),
    (9007199254740992.0, "9007199254740992"),
    (9007199254740994.0, "9007199254740994"),
    (18446744073709551616.0, "18446744073709552000"),
    (1.1805916207174113e21, "1.1805916207174113e+21"),
    (1e300, "1e+300"),
    (1.7976931348623157e308, "1.7976931348623157e+308"),
    (5e-324, "5e-324"),
    (2.2250738585072014e-308, "2.2250738585072014e-308"),
    (1e-300, "1e-300"),
    (std::f64::consts::PI, "3.141592653589793"),
    (std::f64::consts::E, "2.718281828459045"),
    (0.5, "0.5"),
    (1.005, "1.005"),
    (4.35, "4.35"),
    (0.000123, "0.000123"),
    (12345.6789, "12345.6789"),
    (5e-7, "5e-7"),
    (4.999999999999999e-7, "4.999999999999999e-7"),
    (10000000000000000.0, "10000000000000000"),
    (12000000000000000.0, "12000000000000000"),
    (12345678901234568.0, "12345678901234568"),
    (0.30000000000000004, "0.30000000000000004"),
    (33.333333333333336, "33.333333333333336"),
    (0.14285714285714285, "0.14285714285714285"),
    (9.5, "9.5"),
    (0.0009765625, "0.0009765625"),
    (9.313225746154785e-10, "9.313225746154785e-10"),
    (0.00003, "0.00003"),
    (33.333333333333336, "33.333333333333336"),
    (f64::INFINITY, "Infinity"),
    (f64::NEG_INFINITY, "-Infinity"),
];

fn feature(value: Value) -> Feature {
    let object: ml_style_vm::Object = [("v".into(), value)].into_iter().collect();
    Feature::new(Properties::Object(object.into()))
}

#[test]
fn strings_convert_like_ecmascript_number() {
    let to_number = compile_expression(&json!(["to-number", ["get", "v"]]), &json!({"type": "number"}), None).unwrap();
    for &(input, expected) in STRING_TO_NUMBER {
        let f = feature(Value::from_json(&json!(input)));
        let ctx = EvalContext::default().with_feature(&f);
        // A failed conversion is a runtime error, as NaN is in ECMAScript.
        match to_number.try_evaluate(&ctx) {
            Ok(value) => {
                let actual = value.as_f64().unwrap();
                assert_eq!(actual.to_bits(), expected.to_bits(), "{input:?}: {actual} vs {expected}");
            }
            Err(_) => assert!(expected.is_nan(), "{input:?} failed, expected {expected}"),
        }
    }
}

#[test]
fn numbers_format_like_ecmascript_string() {
    let to_string = compile_expression(&json!(["to-string", ["get", "v"]]), &json!({"type": "string"}), None).unwrap();
    for &(number, expected) in NUMBER_TO_STRING {
        assert_eq!(ml_style_vm::js::number_to_string(number), expected, "{number:e}");
        if number.is_finite() {
            let f = feature(Value::Number(number));
            let value = to_string.evaluate(&EvalContext::default().with_feature(&f));
            assert_eq!(value.as_str(), Some(expected), "to-string {number:e}");
        }
    }
}

// Generated with ECMAScript `a % b`: the result takes the sign of the dividend.
const REMAINDER: &[(f64, f64, f64)] = &[
    (-7.0, 3.0, -1.0),
    (7.0, -3.0, 1.0),
    (-7.0, -3.0, -1.0),
    (-5.5, 2.0, -1.5),
    (5.5, -2.0, 1.5),
    (-0.0, 3.0, -0.0),
    (-6.0, 3.0, -0.0),
    (0.3, 0.1, 0.09999999999999998),
    (-1e300, 7.0, -1.0),
    (7.0, 0.0, f64::NAN),
    (-7.0, f64::INFINITY, -7.0),
    (f64::INFINITY, 3.0, f64::NAN),
];

#[test]
fn remainder_keeps_the_sign_of_the_dividend() {
    let rem = compile_expression(
        &json!(["%", ["number", ["get", "a"]], ["number", ["get", "b"]]]),
        &json!({"type": "number"}),
        None,
    )
    .unwrap();
    for &(a, b, expected) in REMAINDER {
        let object: ml_style_vm::Object =
            [("a".into(), Value::Number(a)), ("b".into(), Value::Number(b))].into_iter().collect();
        let f = Feature::new(Properties::Object(object.into()));
        let ctx = EvalContext::default().with_feature(&f);
        let check = |name: &str, value: Value| {
            let actual = value.as_f64().unwrap();
            assert!(
                actual.to_bits() == expected.to_bits() || actual.is_nan() && expected.is_nan(),
                "{name}: {a} % {b} = {actual}, expected {expected}"
            );
        };
        check("compiled", rem.try_evaluate(&ctx).unwrap());
        #[cfg(feature = "internal-testing")]
        check("tree", rem.evaluate_tree(&ctx).unwrap());
    }
}
