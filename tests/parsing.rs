use ml_style_vm::{EvalContext, compile_expression};
use serde_json::json;

#[test]
fn scalar_shorthand_preserves_literal_coercions_and_errors() {
    for (value, ty) in [
        (json!(null), "value"),
        (json!(false), "boolean"),
        (json!(-0.0), "number"),
        (json!("red"), "color"),
        (json!("invalid"), "color"),
        (json!(true), "number"),
    ] {
        let spec = json!({"type":ty});
        let parse = |input| {
            compile_expression(input, &spec, None).map(|expr| {
                let result = expr.try_evaluate(&EvalContext::default()).unwrap();
                (expr.type_name(), result.to_json().to_string())
            })
        };
        assert_eq!(parse(&value), parse(&json!(["literal", value])));
    }
}

#[test]
fn unknown_operator_reports_its_name_position() {
    let errors = compile_expression(&json!(["+", 1, ["unknown-op"]]), &json!({"type":"number"}), None).unwrap_err();
    assert_eq!(errors[0].path, "[2][0]");
    assert!(errors[0].message.contains("unknown-op"));
}

#[test]
fn overloads_report_one_error_after_rejecting_all_candidates() {
    let spec = json!({"type":"boolean"});
    let mismatch = compile_expression(&json!(["all", true, "wrong"]), &spec, None).unwrap_err();
    assert_eq!(mismatch.len(), 1);
    assert!(mismatch[0].path.is_empty());
    assert_eq!(
        mismatch[0].message,
        "Expected arguments of type (boolean, boolean) | (boolean...), but found (boolean, string) instead."
    );

    let syntax = compile_expression(&json!(["all", true, ["unknown-op"]]), &spec, None).unwrap_err();
    assert_eq!(syntax.len(), 1);
    assert_eq!(syntax[0].path, "[2][0]");
}

#[test]
fn curve_diagnostics_keep_source_indices_and_validate_the_method_first() {
    for (input, key, message) in [
        (json!(["step", ["zoom"], 1, 4, 2, 4, 3]), "[5]", "strictly ascending"),
        (json!(["interpolate", ["linear"], ["zoom"], 0, 1, ["get", "stop"], 2]), "[5]", "literal numeric"),
        (json!(["interpolate", ["cubic-bezier", 0, 1, 2, 3]]), "[1]", "Cubic bezier"),
        (json!(["interpolate", ["exponential"]]), "[1][1]", "numeric base"),
        (json!(["interpolate", []]), "[1]", "nonempty array starting with its name"),
        (json!(["step", ["zoom"], 1, 3, "wrong"]), "[4]", "number"),
    ] {
        let errors = compile_expression(&input, &json!({"type":"number"}), None).unwrap_err();
        assert_eq!(errors[0].path, key, "{input}");
        assert!(errors[0].message.contains(message), "{errors:?}");
    }
}

#[test]
fn formatted_sections_consume_only_their_own_options() {
    let input = json!(["format", "A", {"font-scale":2}, "B", "C", {"vertical-align":"top"}]);
    let expr = compile_expression(&input, &json!({"type":"formatted"}), None).unwrap();
    let result = expr.try_evaluate(&EvalContext::default()).unwrap().to_json();
    let sections = result["sections"].as_array().unwrap();
    assert_eq!(sections.len(), 3);
    assert_eq!(sections[0]["scale"], 2.0);
    assert!(sections[1]["scale"].is_null() && sections[1]["verticalAlign"].is_null());
    assert_eq!(sections[2]["verticalAlign"], "top");
}

#[test]
fn argument_counts_exclude_the_operator_name() {
    for (input, key, message) in [
        (json!(["image"]), "", "'image' expects one argument (the image name), but received 0."),
        (json!(["image", "pin", "extra"]), "", "'image' expects one argument (the image name), but received 2."),
        (
            json!(["concat", ["number-format", 12]]),
            "[1]",
            "'number-format' expects two arguments (a number and an options object), but received 1.",
        ),
    ] {
        let errors = compile_expression(&input, &json!({}), None).unwrap_err();
        assert_eq!(errors.len(), 1, "{input}");
        assert_eq!(errors[0].path, key);
        assert_eq!(errors[0].message, message);
    }
}

#[test]
fn property_errors_identify_the_unsupported_input_or_curve() {
    let fixed = json!({"type":"number"});
    let stepped = json!({"type":"number", "expression":{"parameters":["zoom"], "interpolated":false}});
    for (input, spec, hint) in [
        (json!(["get", "width"]), &fixed, "feature data"),
        (json!(["zoom"]), &fixed, "Remove the 'zoom' expression"),
        (json!(["interpolate", ["linear"], ["zoom"], 0, 1, 12, 3]), &stepped, "Use 'step'"),
    ] {
        let errors = ml_style_vm::compile_property_expression(&input, spec, None).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains(hint), "{errors:?}");
    }
}

#[test]
fn zoom_curve_survives_nested_let_and_coalesce() {
    let spec = json!({"type":"number", "expression":{"parameters":["zoom"], "interpolated":true}});
    let mut input = json!(["interpolate", ["linear"], ["zoom"], 2, 10, 8, 20]);
    for i in 0..12 {
        input = json!(["let", format!("v{i}"), 1, ["coalesce", input, 0]]);
    }
    let expr = ml_style_vm::compile_property_expression(&input, &spec, None).unwrap();
    assert_eq!(expr.zoom_stops(), [2., 8.]);
    assert_eq!(expr.interpolation(), Some(ml_style_vm::Interpolation::Linear));
}

#[test]
fn zoom_diagnostics_preserve_wrapper_precedence() {
    let spec = json!({"type":"number", "expression":{"parameters":["zoom"]}});
    let curve = json!(["step", ["zoom"], 0, 3, 1]);
    let nested = json!(["+", curve, 1]);
    for (input, message) in [
        (json!(["+", nested, curve]), "Only one zoom-based"),
        (json!(["let", "v", nested, curve]), "Only one zoom-based"),
        (json!(["coalesce", curve, nested, curve]), "Only one zoom-based"),
        (json!(["let", "v", curve, curve]), "Only one zoom-based"),
        (json!(["coalesce", curve, curve]), "Only one zoom-based"),
        (json!(["coalesce", nested, curve, curve]), "top-level"),
        (json!(["coalesce", curve, curve, nested]), "top-level"),
        (json!(["let", "v", nested, ["coalesce", curve, curve]]), "Only one zoom-based"),
    ] {
        let errors = ml_style_vm::compile_property_expression(&input, &spec, None).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].message.contains(message), "{input} {errors:?}");
    }
}

#[test]
fn incomplete_branches_describe_the_expected_pairs() {
    for (input, hint) in [
        (json!(["case", true, 1]), "condition/output pairs followed by a fallback"),
        (json!(["match", "road", "road", 1, "path", 2]), "label/output pairs and a final fallback"),
        (json!(["step", 1, 0, 5]), "an input and a default output"),
        (json!(["interpolate-hcl", ["linear"], 1, 0, "red", 5]), "an interpolation method and an input"),
    ] {
        let errors = compile_expression(&input, &json!({}), None).unwrap_err();
        assert_eq!(errors.len(), 1);
        let message = &errors[0].message;
        assert!(message.contains(input[0].as_str().unwrap()) && message.contains(hint), "{message}");
    }
}

#[test]
fn zoom_curve_wrappers_keep_the_outer_curve_and_check_other_children() {
    let spec = json!({"type":"number","expression":{"parameters":["zoom"],"interpolated":true}});
    let compile = |input: &serde_json::Value| ml_style_vm::compile_property_expression(input, &spec, None);
    let a = json!(["step", ["zoom"], 0, 3, 1]);
    let b = json!(["step", ["zoom"], 0, 6, 2]);
    let nested = json!(["let", "x", 1, ["coalesce", ["let", "y", 2, a], 0]]);
    let expr = compile(&nested).unwrap();
    assert_eq!(expr.zoom_stops(), compile(&a).unwrap().zoom_stops());
    for input in [json!(["let", "x", b, a]), json!(["coalesce", a, b])] {
        assert!(compile(&input).unwrap_err()[0].message.contains("Only one zoom-based"));
    }
    assert!(compile(&json!(["let", "x", b, 1])).unwrap_err()[0].message.contains("top-level"));
}

#[test]
fn assertion_diagnostics_preserve_operand_indices_and_last_candidate_type() {
    let spec = json!({});
    for (input, key, message) in [
        (json!(["+", 1, ["number"]]), "[2]", "Expected at least one argument."),
        (
            json!(["length", ["array", "object", ["get", "x"]]]),
            "[1][1]",
            r#"The item type argument of "array" must be one of string, number, boolean"#,
        ),
        (
            json!(["length", ["array", "number", -1, ["get", "x"]]]),
            "[1][2]",
            r#"The length argument to "array" must be a positive integer literal"#,
        ),
    ] {
        let errors = compile_expression(&input, &spec, None).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].path, key);
        assert_eq!(errors[0].message, message);
    }
    let expr = compile_expression(&json!(["+", 1, ["number", ["get", "x"], false]]), &spec, None).unwrap();
    let error = expr.try_evaluate(&EvalContext::default()).unwrap_err();
    assert_eq!(error.path, "[2]");
    assert_eq!(error.message, "Expected value to be of type number, but found boolean instead.");
    let input = json!(["array", "number", null, ["get", "x"], ["literal", [1, 2]]]);
    let expr = compile_expression(&input, &spec, None).unwrap();
    assert_eq!(expr.try_evaluate(&EvalContext::default()).unwrap().to_js_string(), "[1,2]");
}

#[test]
fn scans_preserve_raw_errors_and_property_defaults() {
    let expr =
        compile_expression(&json!(["number", ["get", "width"]]), &json!({"type":"number", "default":7}), None).unwrap();
    let feature = ml_style_vm::Feature::default();
    let ctx = EvalContext::at_zoom(12.).with_feature(&feature);
    let mut scan = expr.scan();
    let property = ml_style_vm::PropertyValue::from(expr.clone());
    let mut fixed = property.scan();
    let error = expr.try_evaluate(&ctx).unwrap_err();
    assert_eq!(scan.try_evaluate(&ctx).unwrap_err(), error);
    assert_eq!(property.try_evaluate(&ctx).unwrap_err(), error);
    assert_eq!(fixed.try_evaluate(&ctx).unwrap_err(), error);
    assert_eq!(scan.evaluate(&ctx).as_f64(), Some(7.));
    assert_eq!(fixed.evaluate(&ctx).as_f64(), Some(7.));
}

#[test]
fn format_rejects_only_a_leading_bare_null() {
    let spec = json!({"type":"formatted"});
    let errors = compile_expression(&json!(["format", null]), &spec, None).unwrap_err();
    assert!(errors[0].message.contains("First argument must be an image or text section"));
    for input in [json!(["format", "a", null]), json!(["format", ["literal", null]])] {
        let expr = compile_expression(&input, &spec, None).unwrap();
        let result = expr.try_evaluate(&EvalContext::default()).unwrap().to_json();
        assert_eq!(result["sections"].as_array().unwrap().last().unwrap()["text"], "");
    }
}

#[test]
fn empty_vertical_alignment_is_omitted() {
    let spec = json!({"type":"formatted"});
    let input = |align| json!(["format", "A", {"vertical-align":align}]);
    let expr = compile_expression(&input(""), &spec, None).unwrap();
    let result = expr.try_evaluate(&EvalContext::default()).unwrap().to_json();
    assert!(result["sections"][0]["verticalAlign"].is_null());
    assert!(compile_expression(&input("middle"), &spec, None).is_err());
}
