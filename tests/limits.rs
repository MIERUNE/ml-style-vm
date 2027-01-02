//! Expressions whose cost could grow faster than their length stay within fixed limits.

use ml_style_vm::GeometryType;
use ml_style_vm::{
    CanonicalTileId, EvalContext, Feature, MAX_BOUND_BYTES, MAX_BUILT_STRING, MAX_SPLIT_PARTS, Properties, Value,
    compile_expression,
};
use serde_json::{Value as Json, json};

fn feature(props: Json) -> Feature {
    let Value::Object(props) = Value::from_json(&props) else { panic!("properties must be an object") };
    Feature::new(Properties::Object(props))
}

fn eval(expr: &Json, ty: &str, props: Json) -> Result<Json, String> {
    let compiled = compile_expression(expr, &json!({ "type": ty }), None).map_err(|e| e[0].message.clone())?;
    let feature = feature(props);
    let ctx = EvalContext::at_zoom(1.0).with_feature(&feature);
    compiled.try_evaluate(&ctx).map(|v| v.to_json()).map_err(|e| e.message)
}

// Deeply nested expressions need more than the default test stack in debug builds.
fn with_large_stack(test: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(64 << 20).spawn(test).unwrap().join().unwrap();
}

// ["let", "v0", input, ["let", "v1", step(v0, v0), ... ["var", "vN"]]]
fn chain(depth: usize, input: Json, step: impl Fn(Json) -> Json) -> Json {
    let mut body = json!(["var", format!("v{depth}")]);
    for i in (1..=depth).rev() {
        body = json!(["let", format!("v{i}"), step(json!(["var", format!("v{}", i - 1)])), body]);
    }
    json!(["let", "v0", input, body])
}

#[test]
fn bindings_referenced_twice_at_every_level_evaluate_once() {
    with_large_stack(|| {
        // Re-evaluating each reference would take 2^40 additions.
        let expr = chain(40, json!(["to-number", ["get", "x"]]), |v| json!(["+", v.clone(), v]));
        let compiled = compile_expression(&expr, &json!({"type": "number"}), None).unwrap();
        let inputs = [feature(json!({"x": 1})), feature(json!({"x": "bad"})), feature(json!({"x": 3}))];
        let mut ctx = EvalContext::default();
        // Reuse both the context and the compiled expression across a failed evaluation.
        for (input, expected) in inputs.iter().zip([Some(1.), None, Some(3.)]) {
            ctx.set_feature(input);
            let result = compiled.try_evaluate(&ctx);
            assert_eq!(result.is_err(), expected.is_none());
            assert_eq!(result.ok().and_then(|v| v.as_f64()), expected.map(|x| x * 2f64.powi(40)));
        }
    });
}

#[test]
fn bindings_are_evaluated_only_when_referenced() {
    let unused = json!(["let", "a", ["error", "unused"], "b", ["get", "x"], ["var", "b"]]);
    assert_eq!(eval(&unused, "number", json!({"x": 5})), Ok(json!(5.0)));
    let used = json!(["let", "a", ["error", "used"], ["case", ["has", "x"], ["var", "a"], 0]]);
    assert_eq!(eval(&used, "number", json!({"x": 5})), Err("used".into()));
    assert_eq!(eval(&used, "number", json!({})), Ok(json!(0.0)));
}

#[test]
fn inner_bindings_shadow_outer_ones() {
    let expr = json!(["let", "a", ["get", "x"], ["+", ["var", "a"], ["let", "a", 10, ["var", "a"]], ["var", "a"]]]);
    assert_eq!(eval(&expr, "number", json!({"x": 1})), Ok(json!(12.0)));
}

// Cross the indexing threshold without adding any work during evaluation.
fn padded_let(mut bindings: Vec<Json>, width: usize, body: Json) -> Json {
    for i in bindings.len() / 2..width {
        bindings.extend([json!(format!("unused{i}")), json!(["error", "unused"])]);
    }
    bindings.push(body);
    Json::Array(bindings)
}

#[test]
fn wide_and_small_scopes_resolve_names_and_report_errors_identically() {
    for (parent_count, count) in [(2, 63), (2, 64), (64, 63), (64, 64), (128, 128)] {
        let mut inner = vec![json!("let"), json!("x"), json!(["error", "shadowed"])];
        for i in 0..count - 2 {
            inner.extend([json!(format!("v{i}")), json!(i)]);
        }
        // Initializers see the parent. Only the body sees the last local x.
        inner.extend([json!("x"), json!(["+", ["var", "x"], 1])]);
        let body = inner.len();
        inner.push(json!(["+", ["var", "x"], ["var", "x"], ["var", "outer"], ["var", "v1"]]));
        let outer = vec![json!("let"), json!("x"), json!(["number", ["get", "x"]]), json!("outer"), json!(3)];
        let parent_body = 1 + 2 * parent_count;
        let mut expr = padded_let(outer, parent_count, Json::Array(inner));
        assert_eq!(eval(&expr, "number", json!({"x": 5})), Ok(json!(16.0)));

        expr[parent_body][body][4] = json!(["var", "missing"]);
        let errors = compile_expression(&expr, &json!({"type":"number"}), None).unwrap_err();
        assert_eq!(errors[0].path, format!("[{parent_body}][{body}][4][1]"));
        assert!(errors[0].message.contains("Unknown variable \"missing\""));
    }
}

#[test]
fn strings_built_from_strings_have_a_maximum_length() {
    with_large_stack(|| {
        // Each level doubles the string.
        let doubling = chain(20, json!(["get", "s"]), |v| json!(["concat", v.clone(), v]));
        let error = eval(&doubling, "string", json!({"s": "ab"})).unwrap_err();
        let limit = format!("{} KiB", MAX_BUILT_STRING >> 10);
        assert!(error.starts_with("\"concat\" would build") && error.contains(&limit), "{error}");
        // `to-string` of `split` grows the string at every level without a binding.
        let mut nested = json!(["get", "s"]);
        for _ in 0..12 {
            nested = json!(["to-string", ["split", ["to-string", nested], ""]]);
        }
        assert!(eval(&nested, "string", json!({"s": "ab"})).is_err());
        // A constant result is evaluated when the expression is compiled.
        let constant = chain(20, json!("ab"), |v| json!(["concat", v.clone(), v]));
        assert!(compile_expression(&constant, &json!({"type": "string"}), None).is_err());
        // Results within the limit, and strings that are not built, are unaffected.
        let long = "x".repeat(MAX_BUILT_STRING + 1);
        assert_eq!(eval(&json!(["to-string", ["get", "s"]]), "string", json!({"s": long})), Ok(json!(long)));
        let within = chain(10, json!(["get", "s"]), |v| json!(["concat", v.clone(), v]));
        assert_eq!(eval(&within, "string", json!({"s": "ab"})), Ok(json!("ab".repeat(1024))));
    });
}

#[test]
fn split_has_a_maximum_number_of_parts() {
    let split = json!(["length", ["split", ["get", "s"], ""]]);
    let at_limit = "x".repeat(MAX_SPLIT_PARTS);
    assert_eq!(eval(&split, "number", json!({"s": at_limit})), Ok(json!(MAX_SPLIT_PARTS as f64)));
    let over = "x".repeat(MAX_SPLIT_PARTS + 1);
    let error = eval(&split, "number", json!({"s": over})).unwrap_err();
    assert!(error.contains(&format!("limit of {MAX_SPLIT_PARTS} parts")) && error.contains("separator"), "{error}");

    // A nonempty delimiter yields one more part than the number of matches.
    let split = json!(["length", ["split", ["get", "s"], "駅"]]);
    let at_limit = "駅".repeat(MAX_SPLIT_PARTS - 1);
    assert_eq!(eval(&split, "number", json!({"s": at_limit})), Ok(json!(MAX_SPLIT_PARTS as f64)));
    assert!(eval(&split, "number", json!({"s": "駅".repeat(MAX_SPLIT_PARTS)})).is_err());
}

#[test]
fn generated_strings_count_utf8_bytes_and_include_join_separators() {
    let spec = json!({"type": "string", "default": "fallback"});
    for (operator, input) in [
        ("concat", json!(["concat", "é", ["get", "s"], "é"])),
        ("join", json!(["join", ["literal", ["é", "é"]], ["get", "s"]])),
    ] {
        let compiled = compile_expression(&input, &spec, None).unwrap();
        let fits = feature(json!({"s": "x".repeat(MAX_BUILT_STRING - 4)}));
        let over = feature(json!({"s": "x".repeat(MAX_BUILT_STRING - 3)}));
        let mut ctx = EvalContext::default().with_feature(&fits);
        let text = compiled.try_evaluate(&ctx).unwrap();
        assert_eq!(text.as_str().unwrap().len(), MAX_BUILT_STRING);
        ctx.set_feature(&over);
        let error = compiled.try_evaluate(&ctx).unwrap_err();
        assert!(error.message.starts_with(&format!("\"{operator}\" would build")), "{}", error.message);
        assert_eq!(error.path, "");
        assert_eq!(compiled.evaluate(&ctx).as_str(), Some("fallback"));
    }
}

#[test]
fn bound_values_held_at_once_are_limited() {
    // Each binding holds a large array until the let ends.
    let per_array = size_of::<Value>() + MAX_SPLIT_PARTS * (size_of::<Value>() + 16);
    let failing = MAX_BOUND_BYTES / per_array;
    let count = failing + 2;
    let text = "x".repeat(MAX_SPLIT_PARTS);
    let names: Vec<String> = (0..count).map(|i| format!("a{i}")).collect();
    let mut expr = vec![json!("let")];
    for name in &names {
        expr.push(json!(name));
        expr.push(json!(["split", ["get", "s"], ""]));
    }
    let lengths: Vec<Json> =
        names.iter().map(|n| json!(["+", ["length", ["var", n]], ["length", ["var", n]]])).collect();
    let body = Json::Array([json!("+")].into_iter().chain(lengths).collect());
    let input = feature(json!({"s": text}));
    let ctx = EvalContext::default().with_feature(&input);
    // The first array past the budget fails. The path leads to its first reference.
    let limit = format!("{} MiB", MAX_BOUND_BYTES >> 20);
    let expected_name = format!("evaluating \"a{failing}\"");
    for width in [count, 64] {
        let padded = padded_let(expr.clone(), width, body.clone());
        let compiled = compile_expression(&padded, &json!({"type": "number"}), None).unwrap();
        let error = compiled.try_evaluate(&ctx).unwrap_err();
        assert!(error.message.contains(&limit) && error.message.contains(&expected_name), "{}", error.message);
        assert_eq!(error.path, format!("[{}][{}][1][1]", 1 + 2 * width, failing + 1));
    }
}

#[test]
fn distance_to_far_longitudes_ends() {
    // Upstream wraps longitude differences by steps of 360, which never ends this far out.
    let line = json!({"type": "LineString", "coordinates": [[3, 3], [3.1e46, 3.9], [3, 4]]});
    let compiled = compile_expression(&json!(["distance", line]), &json!({"type": "number"}), None).unwrap();
    let mut feature = Feature::default();
    feature.geometry_type = Some(GeometryType::Point);
    let paths = vec![vec![[4096.0, 4096.0]]];

    let ctx = EvalContext::default().with_feature(&feature);
    let shape = Shape::new(&feature, CanonicalTileId { z: 3, x: 4, y: 2 }, paths);

    let distance = compiled.try_evaluate_spatial(&ctx, &shape.row()).unwrap().as_f64().unwrap();
    assert!(distance.is_finite(), "{distance}");
}

#[test]
fn bound_values_are_released_when_their_let_ends() {
    // More than the limit over all evaluations, but within it at any one time.
    let read = json!(["length", ["var", "a"]]);
    let expr = json!(["let", "a", ["split", ["get", "s"], ""], ["+", read, read]]);
    let compiled = compile_expression(&expr, &json!({"type": "number"}), None).unwrap();
    let input = feature(json!({"s": "x".repeat(MAX_SPLIT_PARTS)}));
    let ctx = EvalContext::default().with_feature(&input);
    for _ in 0..8 {
        let length = compiled.try_evaluate(&ctx).unwrap();
        assert_eq!(length.as_f64(), Some(2.0 * MAX_SPLIT_PARTS as f64));
    }
}

#[test]
fn bindings_read_once_are_not_held() {
    // Each binding is evaluated where its only var reads it, so none counts against the limit.
    let names: Vec<String> = (0..8).map(|i| format!("a{i}")).collect();
    let mut expr = vec![json!("let")];
    for name in &names {
        expr.push(json!(name));
        expr.push(json!(["split", ["get", "s"], ""]));
    }
    let lengths = names.iter().map(|n| json!(["length", ["var", n]]));
    let body = Json::Array([json!("+")].into_iter().chain(lengths).collect());
    let input = feature(json!({"s": "x".repeat(MAX_SPLIT_PARTS)}));
    let ctx = EvalContext::default().with_feature(&input);
    for width in [names.len(), 64] {
        let padded = padded_let(expr.clone(), width, body.clone());
        let compiled = compile_expression(&padded, &json!({"type": "number"}), None).unwrap();
        assert_eq!(compiled.try_evaluate(&ctx).unwrap().as_f64(), Some(8.0 * MAX_SPLIT_PARTS as f64));
    }
}

#[test]
fn split_feeding_join_or_at_matches_the_array_result() {
    let join = |delimiter: &str| json!(["join", ["split", ["get", "s"], delimiter], "+"]);
    let first = |delimiter: &str| json!(["at", 0, ["split", ["get", "s"], delimiter]]);
    // Reading the parts twice keeps them as an array.
    let stored = |delimiter: &str| {
        let parts = json!(["var", "parts"]);
        json!([
            "let",
            "parts",
            ["split", ["get", "s"], delimiter],
            ["concat", ["join", parts, "+"], "|", ["at", 0, parts]]
        ])
    };
    for text in ["", ";", "a", "a;b", ";a;;b;", "a; b", "駅;前"] {
        for delimiter in [";", "; ", ";;", "", "a;b"] {
            let props = json!({"s": text});
            let joined = eval(&join(delimiter), "string", props.clone());
            // An empty delimiter splits the empty string into no parts.
            let head = eval(&first(delimiter), "string", props.clone()).unwrap_or_else(|error| {
                assert!(text.is_empty() && delimiter.is_empty() && error.contains("out of bounds"), "{error}");
                Json::Null
            });
            let expected = match eval(&stored(delimiter), "string", props) {
                Ok(both) => both.as_str().unwrap().split_once('|').map(|(j, h)| (json!(j), json!(h))).unwrap(),
                Err(_) => (joined.clone().unwrap(), Json::Null),
            };
            assert_eq!((joined.unwrap(), head), expected, "{text:?} split by {delimiter:?}");
        }
    }
    let error = eval(&json!(["at", 1, ["split", ["get", "s"], ";"]]), "string", json!({"s": "a"})).unwrap_err();
    assert_eq!(error, "Array index out of bounds: 1 > 0.");
}

#[test]
fn joining_an_unsplit_text_keeps_the_string_limit() {
    let expr = json!(["join", ["split", ["get", "s"], ";"], "+"]);
    let mut text = "x".repeat(MAX_BUILT_STRING);
    assert_eq!(eval(&expr, "string", json!({"s": text})).unwrap().as_str().unwrap().len(), MAX_BUILT_STRING);
    text.push('x');
    assert!(eval(&expr, "string", json!({"s": text})).unwrap_err().contains("would build a string longer"));
}

#[test]
fn image_candidates_preserve_concat_limits_and_short_circuiting() {
    let expr = compile_expression(
        &json!(["coalesce", ["image", "pin"], ["image", ["concat", "駅", ["get", "id"]]]]),
        &Json::Null,
        None,
    )
    .unwrap();
    let suffix = "x".repeat(MAX_BUILT_STRING - "駅".len());
    let fits = feature(json!({"id": suffix}));
    let over = feature(json!({"id": format!("{suffix}x")}));
    let mut ctx = EvalContext::default().with_feature(&fits);
    let images = [format!("駅{suffix}")];
    ctx = ctx.with_available_images(&images);
    let Value::ResolvedImage(image) = expr.try_evaluate(&ctx).unwrap() else { panic!() };
    assert_eq!(image.name, images[0]);
    assert!(image.available);

    ctx = EvalContext::new(&fits);
    assert_eq!(expr.try_evaluate(&ctx).unwrap().as_str(), Some("pin"));
    ctx.set_feature(&over);
    let err = expr.try_evaluate(&ctx).unwrap_err();
    assert_eq!(err.path, "[2][1]");
    assert!(err.message.contains("concat"));

    let pins = ["pin".to_owned()];
    ctx = ctx.with_available_images(&pins);
    let Value::ResolvedImage(image) = expr.try_evaluate(&ctx).unwrap() else { panic!() };
    assert_eq!(image.name, "pin");
}

#[test]
fn image_name_conversion_reports_the_innermost_exceeded_limit() {
    let expr = compile_expression(&json!(["image", ["concat", "p", ["to-string", ["get", "id"]]]]), &Json::Null, None)
        .unwrap();
    // A one-element JSON array adds two quotes and two brackets.
    for (id, path, op) in [
        (json!(["a".repeat(MAX_BUILT_STRING - 3)]), "[1][2]", "to-string"),
        (json!(["a".repeat(MAX_BUILT_STRING - 4)]), "[1]", "concat"),
        (json!("a".repeat(MAX_BUILT_STRING + 1)), "[1]", "concat"),
    ] {
        let f = feature(json!({"id":id}));
        let ctx = EvalContext::default().with_feature(&f);
        let err = expr.try_evaluate(&ctx).unwrap_err();
        assert_eq!(err.path, path);
        assert!(err.message.contains(op));
    }
}

#[test]
fn nested_json_counts_escaped_bytes_in_to_string_and_concat() {
    for (expr, prefix) in [(json!(["to-string", ["get", "x"]]), ""), (json!(["concat", "駅", ["get", "x"]]), "駅")] {
        let mut text = String::from("駅\"\n");
        let encoded = json!({"label":text}).to_string();
        text.push_str(&"x".repeat(MAX_BUILT_STRING - prefix.len() - encoded.len()));
        let props = |value: &str| json!({"x":{"label":value}});
        let result = eval(&expr, "string", props(&text)).unwrap();
        assert_eq!(result.as_str().unwrap().len(), MAX_BUILT_STRING);
        text.push('!');
        let error = eval(&expr, "string", props(&text)).unwrap_err();
        assert!(error.contains("would build a string longer"), "{expr} {error}");
    }
}

#[test]
fn the_binding_limit_names_the_shadowing_variable_and_its_path() {
    // Both bindings are named "a". The path tells the inner one apart.
    let per_array = size_of::<Value>() + MAX_SPLIT_PARTS * (size_of::<Value>() + 16);
    let outer_count = MAX_BOUND_BYTES / per_array;
    let big = json!(["split", ["get", "s"], ""]);
    let pair = json!(["+", ["length", ["var", "a"]], ["length", ["var", "b0"]]]);
    let inner = json!(["let", "a", big, ["+", pair, ["length", ["var", "a"]]]]);
    // Only a binding read more than once is held, so read the outer ones again after the inner let.
    let read = |name: &str| json!(["length", ["var", name]]);
    let mut outer_names = vec![String::from("a")];
    outer_names.extend((0..outer_count - 1).map(|i| format!("b{i}")));
    let mut expr = vec![json!("let")];
    for name in &outer_names {
        expr.push(json!(name));
        expr.push(big.clone());
    }
    let mut sum = vec![json!("+")];
    sum.extend(outer_names.iter().map(|n| read(n)));
    sum.push(inner);
    sum.extend(outer_names.iter().map(|n| read(n)));
    expr.push(Json::Array(sum));
    let compiled = compile_expression(&Json::Array(expr), &json!({"type": "number"}), None).unwrap();
    let input = feature(json!({"s": "x".repeat(MAX_SPLIT_PARTS)}));
    let ctx = EvalContext::default().with_feature(&input);
    let error = compiled.try_evaluate(&ctx).unwrap_err();
    assert!(error.message.contains("evaluating \"a\""), "{}", error.message);
    assert_eq!(error.path, format!("[{}][{}][3][1][1][1]", 1 + 2 * outer_count, outer_count + 1));
}

fn nested_expression(op: &str, depth: usize) -> Json {
    let mut expr = if op == "all" { json!(["has", "x"]) } else { json!(["zoom"]) };
    for _ in 1..depth {
        let mut args = vec![Json::from(op)];
        match op {
            "all" => args.extend([json!(true), expr]),
            "+" => args.extend([json!(1), expr]),
            "case" => args.extend([json!(true), expr, json!(0)]),
            "coalesce" => args.extend([expr, json!(0)]),
            _ => unreachable!(),
        }
        expr = Json::Array(args);
    }
    expr
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn depth_limit_compiles_and_evaluates_on_one_mib_in_release() {
    // Unoptimized native frames are much larger. Exercise the same inputs in debug.
    std::thread::Builder::new()
        .stack_size(if cfg!(debug_assertions) { 8 << 20 } else { 1 << 20 })
        .spawn(|| {
            for (op, ty, result) in [
                ("all", "boolean", json!(true)),
                ("+", "number", json!(128.0)),
                ("case", "number", json!(1.0)),
                ("coalesce", "number", json!(1.0)),
            ] {
                assert_eq!(eval(&nested_expression(op, 128), ty, json!({"x":1})).unwrap(), result, "{op}");
            }
            let mut nested_any = json!(["has", "x"]);
            for _ in 1..128 {
                nested_any = json!(["any", false, nested_any]);
            }
            assert_eq!(eval(&nested_any, "boolean", json!({"x":1})).unwrap(), json!(true));

            let steps = 125usize;
            let mut nested_let = json!(["var", format!("v{steps}")]);
            for i in (1..=steps).rev() {
                nested_let = json!(["let", format!("v{i}"), ["+", ["var", format!("v{}", i - 1)], 1], nested_let]);
            }
            nested_let = json!(["let", "v0", ["zoom"], nested_let]);
            assert_eq!(eval(&nested_let, "number", json!({"x":1})).unwrap(), json!(1.0 + steps as f64));

            let mut nested_format = json!(["format", ["get", "s"], {}]);
            for _ in 0..63 {
                nested_format = json!(["format", ["to-string", nested_format], {}]);
            }
            let compiled = compile_expression(&nested_format, &json!({"type": "formatted"}), None).unwrap();
            let f = feature(json!({"s": "ok"}));
            let ctx = EvalContext::at_zoom(1.0).with_feature(&f);
            assert_eq!(compiled.try_evaluate(&ctx).unwrap().to_js_string(), "ok");
            drop(compiled);
        })
        .unwrap()
        .join()
        .unwrap();
}

// One check of the whole style stands in for the checks of each declaration. A style that
// exceeds the limit anywhere goes back to those, with the same layers and diagnostics.
#[test]
fn a_deep_extension_does_not_change_how_other_declarations_compile() {
    use ml_style_vm::style::{CompiledLayers, Style};
    let compile = |style: &Json| {
        let (layers, diagnostics) = CompiledLayers::compile(style);
        let layers: Vec<_> = layers
            .iter()
            .map(|l| (format!("{l:?}"), l.layout_group_index(), l.layout_zoom_group_index(), l.has_uncompiled_inputs()))
            .collect();
        (layers, diagnostics)
    };
    // A paint value sits inside the list of layers, the layer and its paint.
    for (depth, bounded, valid) in [(125, true, true), (126, false, true), (128, false, true), (129, false, false)] {
        let width = (0..depth).fold(json!(1), |inner, _| json!(["+", inner]));
        let style = json!({"version":8,"sources":{"s":{"type":"geojson","data":"x.json"}},"layers":[
            {"id":"a","type":"line","source":"s","filter":["has","x"],"layout":{"line-cap":"round"},"paint":{"line-width":width}},
            {"id":"b","type":"line","source":"s","filter":["has","x"],"layout":{"line-cap":"round"},"paint":{"line-color":["get"]}},
            {"id":"c","ref":"a"}
        ]});
        let mut deep = style.clone();
        deep["layers"][1]["metadata"] = nested_expression("+", 130);
        let (layers, diagnostics) = compile(&style);
        assert_eq!(compile(&deep), (layers.clone(), diagnostics.clone()), "{depth}");
        assert_eq!(diagnostics.iter().any(|d| d.path.starts_with("layers[0]")), !valid, "{depth}");
        assert_eq!(layers.iter().map(|l| l.1).collect::<Vec<_>>(), [0, 0, 0], "{depth}");
        // Edits need every declaration within the limit.
        assert_eq!(Style::parse_lenient_with_editor(style).1.is_some(), bounded, "{depth}");
        assert!(Style::parse_lenient_with_editor(deep).1.is_none(), "{depth}");
    }
}

#[test]
fn excessive_depth_is_reported_before_recursive_parsing() {
    let expr = nested_expression("all", 129);
    let errors = compile_expression(&expr, &json!({}), None).err().unwrap();
    assert!(errors[0].message.contains("ml-style-vm's limit of 128 levels of nesting"));
    assert!(errors[0].message.contains("Flatten nested"));
    assert_eq!(ml_style_vm::compile_filter(&expr, None).err().unwrap(), errors);

    let literal = Json::Array(vec![json!("literal"), nested_expression("+", 128)]);
    assert_eq!(compile_expression(&literal, &json!({}), None).err().unwrap(), errors);
    let mut function = json!({"property": "x"});
    function["default"] = nested_expression("+", 128);
    assert_eq!(compile_expression(&function, &json!({}), None).err().unwrap(), errors);

    let mut style = json!({"version":8,"layers":[{"id":"l","type":"line","paint":{}}]});
    style["layers"][0]["paint"]["line-width"] = nested_expression("+", 129);
    let diagnostics = ml_style_vm::style::CompiledLayers::compile(&style).1;
    assert!(diagnostics.iter().any(|d| d.path.contains("line-width") && d.message.contains("128")));
}

#[test]
fn excessive_depth_bypasses_style_sharing_and_optimization() {
    use ml_style_vm::style::{CompiledLayers, optimize};
    let mut style = json!({"layers":[
        {"id":"a","type":"line","layout":{},"paint":{}},
        {"id":"b","type":"line","layout":{},"paint":{}}
    ]});
    for layer in style["layers"].as_array_mut().unwrap() {
        layer["filter"] = nested_expression("all", 129);
        layer["layout"]["line-cap"] = nested_expression("case", 129);
        layer["paint"]["line-width"] = nested_expression("+", 129);
    }
    let (layers, diagnostics) = CompiledLayers::compile(&style);
    assert_eq!(diagnostics.iter().filter(|d| d.message.contains("128")).count(), 6);
    assert_eq!(layers[1].layout_group_index(), 1);
    assert_eq!(layers[1].layout_zoom_group_index(), 1);
    assert_eq!(optimize(&mut style), 0);
    let mut function = json!({"type":"identity","property":"x"});
    function["default"] = nested_expression("+", 128);
    let error = ml_style_vm::convert_function(&function, &json!({"type":"number"})).unwrap_err();
    assert!(error[0].message.contains("128"));
}

#[test]
fn first_part_still_checks_split_limit() {
    let expr = json!(["at", 0, ["split", ["get", "s"], ";"]]);
    assert_eq!(eval(&expr, "string", json!({"s": ";".repeat(MAX_SPLIT_PARTS - 1)})), Ok(json!("")));
    let error = eval(&expr, "string", json!({"s": ";".repeat(MAX_SPLIT_PARTS)})).unwrap_err();
    assert!(error.contains("limit"), "{error}");
}

proptest::proptest! {
    #[test]
    fn first_part_matches_materialized_split(
        text in "[a;駅🙂]{0,80}", sep in "[a;駅🙂]{1,4}"
    ) {
        let expr = json!(["at", 0, ["split", ["get", "s"], sep]]);
        let got = eval(&expr, "string", json!({"s": text}));
        let expected = text.split(sep.as_str()).next().unwrap();
        proptest::prop_assert_eq!(got, Ok(json!(expected)));
    }
}

#[test]
fn large_match_and_step_compile_and_evaluate_quickly() {
    use std::time::{Duration, Instant};

    const BUDGET: Duration = Duration::from_secs(10);

    // 1. Large string match (1,024 labels across single- and multi-label arms).
    let mut string_match = vec![json!("match"), json!(["get", "k"])];
    for i in 0..512 {
        string_match.push(json!([format!("key-{i}-a"), format!("key-{i}-b")]));
        string_match.push(json!(i as f64));
    }
    string_match.push(json!(-1.0));
    let start = Instant::now();
    let compiled = compile_expression(&Json::Array(string_match), &json!({"type": "number"}), None).unwrap();
    assert!(start.elapsed() < BUDGET, "large string match compile took {:?}", start.elapsed());
    let f_hit = feature(json!({"k": "key-511-b"}));
    let f_miss = feature(json!({"k": "absent"}));
    assert_eq!(compiled.try_evaluate(&EvalContext::new(&f_hit)).unwrap().as_f64(), Some(511.0));
    assert_eq!(compiled.try_evaluate(&EvalContext::new(&f_miss)).unwrap().as_f64(), Some(-1.0));

    // 2. Large numeric match (1,024 integer labels) as a filter + constraints analysis.
    let mut num_match = vec![json!("match"), json!(["get", "n"])];
    for i in 0..1024 {
        num_match.push(json!(i));
        num_match.push(json!(i % 2 == 0));
    }
    num_match.push(json!(false));
    let start = Instant::now();
    let compiled_filter = ml_style_vm::compile_filter(&Json::Array(num_match), None).unwrap();
    let constraints = compiled_filter.filter_constraints(0.0..24.0);
    assert!(start.elapsed() < BUDGET, "large numeric match compile+constraints took {:?}", start.elapsed());
    let f_even = feature(json!({"n": 1022}));
    let f_odd = feature(json!({"n": 1023}));
    assert!(compiled_filter.evaluate(&EvalContext::new(&f_even)).is_truthy());
    assert!(!compiled_filter.evaluate(&EvalContext::new(&f_odd)).is_truthy());
    assert!(constraints.may_match(10.0, &f_even.properties));

    // 3. Large step curve (512 stops on both zoom and feature property).
    for input_expr in [json!(["zoom"]), json!(["number", ["get", "n"], 0])] {
        let mut step = vec![json!("step"), input_expr, json!(0.0)];
        for i in 1..=512 {
            step.push(json!(i as f64 * 0.05));
            step.push(json!(i as f64));
        }
        let start = Instant::now();
        let compiled_step = compile_expression(&Json::Array(step), &json!({"type": "number"}), None).unwrap();
        assert!(start.elapsed() < BUDGET, "large step compile took {:?}", start.elapsed());
        let f = feature(json!({"n": 25.6}));
        let ctx = EvalContext::at_zoom(25.6).with_feature(&f);
        assert_eq!(compiled_step.try_evaluate(&ctx).unwrap().as_f64(), Some(512.0));
    }
}

#[test]
fn deeply_nested_and_wide_let_chains_stay_bounded_at_compile_time() {
    use std::time::{Duration, Instant};

    const BUDGET: Duration = Duration::from_secs(10);

    with_large_stack(|| {
        // Deep diamond let chain where every variable is referenced twice (CSE / IR stress).
        let diamond = chain(48, json!(["number", ["get", "x"], 1]), |v| json!(["+", v.clone(), v]));
        let start = Instant::now();
        let compiled = compile_expression(&diamond, &json!({"type": "number"}), None).unwrap();
        assert!(start.elapsed() < BUDGET, "diamond let compile took {:?}", start.elapsed());
        let f = feature(json!({"x": 1.0}));
        let got = compiled.try_evaluate(&EvalContext::new(&f)).unwrap().as_f64().unwrap();
        assert_eq!(got, 2f64.powi(48));

        // Wide let with 128 bindings in a single scope all referenced in an arithmetic sum.
        let mut wide = vec![json!("let")];
        let mut sum = vec![json!("+")];
        for i in 0..128 {
            let name = format!("b{i}");
            wide.push(json!(name));
            wide.push(json!(["+", ["number", ["get", "x"], 0], i as f64]));
            sum.push(json!(["var", name]));
        }
        wide.push(Json::Array(sum));
        let start = Instant::now();
        let compiled_wide = compile_expression(&Json::Array(wide), &json!({"type": "number"}), None).unwrap();
        assert!(start.elapsed() < BUDGET, "wide let compile took {:?}", start.elapsed());
        let expected_sum: f64 = (0..128).map(|i| 1.0 + i as f64).sum();
        assert_eq!(compiled_wide.try_evaluate(&EvalContext::new(&f)).unwrap().as_f64(), Some(expected_sum));
    });
}

#[test]
fn large_filter_plan_and_batch_compile_and_evaluate_within_budget() {
    use ml_style_vm::{Environment, plan::FilterPlan};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    const BUDGET: Duration = Duration::from_secs(10);

    let mut filters = Vec::with_capacity(256);
    for i in 0..64 {
        filters.push(Arc::new(
            ml_style_vm::compile_filter(&json!(["==", ["get", "class"], format!("cls-{i}")]), None).unwrap(),
        ));
    }
    for i in 0..64 {
        filters.push(Arc::new(ml_style_vm::compile_filter(&json!([">=", ["get", "rank"], i as f64]), None).unwrap()));
    }
    for i in 0..64 {
        filters.push(Arc::new(
            ml_style_vm::compile_filter(
                &json!([
                    "all",
                    ["==", ["get", "class"], format!("cls-{}", i % 16)],
                    ["<", ["get", "rank"], (i + 1) as f64]
                ]),
                None,
            )
            .unwrap(),
        ));
    }
    for i in 0..64 {
        let members: Vec<String> = (0..8).map(|j| format!("cls-{}", (i + j) % 64)).collect();
        filters.push(Arc::new(
            ml_style_vm::compile_filter(&json!(["in", ["get", "class"], ["literal", members]]), None).unwrap(),
        ));
    }

    let start = Instant::now();
    let plan = FilterPlan::new(&filters);
    let mut scan = plan.scan(&Environment::at_zoom(10.0));
    assert!(start.elapsed() < BUDGET, "large FilterPlan compile took {:?}", start.elapsed());

    let f = feature(json!({"class": "cls-10", "rank": 20.0})).with_geometry_type(GeometryType::LineString);
    let ctx = EvalContext::at_zoom(10.0).with_feature(&f);
    let expected: Vec<bool> = filters.iter().map(|e| e.evaluate(&ctx).is_truthy()).collect();
    let mut out_plan = vec![false; filters.len()];
    let mut out_scan = vec![false; filters.len()];
    plan.evaluate(&ctx, &mut out_plan).unwrap();
    scan.evaluate(&f, &mut out_scan).unwrap();
    assert_eq!(out_plan, expected);
    assert_eq!(out_scan, expected);

    #[cfg(feature = "internal-testing")]
    {
        use ml_style_vm::plan::FilterBatch;
        let refs: Vec<&_> = filters.iter().map(Arc::as_ref).collect();
        let batch_start = Instant::now();
        let batches = FilterBatch::compile(&refs);
        assert!(batch_start.elapsed() < BUDGET, "large FilterBatch compile took {:?}", batch_start.elapsed());
        for (range, batch) in &batches {
            let result = batch.evaluate(10.0, GeometryType::LineString, &f.properties);
            for (i, slot) in range.clone().zip(batch.slots()) {
                if let Some(matched) = result.get(slot) {
                    assert_eq!(matched, expected[i], "FilterBatch mismatch at slot {i}");
                }
            }
        }
    }
}

#[test]
fn style_input_counts_entries_before_deserialization() {
    use ml_style_vm::style::StyleLimits;

    for (text, count) in [
        ("null", 1),
        (" \t[ ]\n", 1),
        (r#"{"x": {}, "y": [null, -1.2e3, true, false]}"#, 7),
        (r#"{"x": [], "x": [1]}"#, 4),
        (r#"{"escaped\"key":[",:{}[]\"\\", "東京", "\u005b"]}"#, 5),
        (r#"{"sources":{"places":{"data":{"features":[{},{}]}}}}"#, 7),
    ] {
        let mut limits = StyleLimits::default();
        limits.max_values = Some(count);
        assert_eq!(limits.parse_json(text).unwrap(), serde_json::from_str::<Json>(text).unwrap());
        limits.max_values = Some(count - 1);
        let errors = limits.parse_json(text).unwrap_err();
        assert!(errors[0].message.contains("values"), "{text}: {errors:?}");
    }

    let mut limits = StyleLimits::default();
    limits.max_values = Some(2);
    // The value budget stops the scan before serde reaches the malformed suffix.
    assert!(limits.parse_json("[1,2,").unwrap_err()[0].message.contains("values"));
    assert!(limits.parse_json("[1").unwrap_err()[0].message.contains("Invalid JSON"));
}

#[test]
fn bounded_style_compilation_preserves_validation_and_nesting_checks() {
    use ml_style_vm::style::{DiagnosticCode, Severity, Style, StyleLimits};

    let text = r#"{"version":8,"sources":{},"layers":[{"id":"海","type":"background"}]} "#;
    let limits = StyleLimits::default().with_max_bytes(text.len()).with_max_values(7).with_max_layers(1);
    let style = Style::parse_str_with_limits(text, limits).unwrap();
    assert_eq!(style.layers()[0].id(), "海");
    let error = &Style::parse_str_with_limits(text, limits.with_max_bytes(text.len() - 1)).unwrap_err()[0];
    assert_eq!(error.severity, Severity::Error);
    assert_eq!(error.code, DiagnosticCode::Structure);
    assert!(error.message.contains("bytes"));
    assert!(limits.with_max_values(6).parse_json(text).unwrap_err()[0].message.contains("values"));
    let limits = limits.with_max_layers(0);
    assert_eq!(Style::parse_str_with_limits(text, limits).unwrap_err()[0].path, "layers");
    let invalid = r#"{"version":7,"sources":{},"layers":[]}"#;
    assert_eq!(Style::parse_str_with_limits(invalid, limits).unwrap_err(), Style::parse_str(invalid).unwrap_err());
    let depth_check = StyleLimits::default().with_max_values(1_000);
    assert!(depth_check.parse_json(&"[".repeat(128)).unwrap_err()[0].message.contains("127"));
    assert!(Style::parse_str(text).is_ok());
}

#[test]
fn stack_safe_json_str_entry_points_reject_adversarial_nesting_and_match_value_apis() {
    use ml_style_vm::{
        compile_expression_str, compile_filter_expression_str, compile_filter_str, compile_property_expression_str,
        style::{DiagnosticCode, Style},
    };

    fn check_json_error(text: &str, expected: &str) {
        let style_error = Style::parse_str(text).unwrap_err();
        assert_eq!(style_error.len(), 1);
        assert_eq!(style_error[0].code, DiagnosticCode::Structure);
        assert!(style_error[0].path.is_empty());
        assert!(style_error[0].message.contains(expected), "{}", style_error[0].message);
        assert_eq!(Style::parse_lenient_str(text).unwrap_err(), style_error);
        assert_eq!(Style::parse_lenient_with_editor_str(text).err().unwrap(), style_error);

        let spec = json!({"type": "number"});
        let errors = compile_expression_str(text, &spec, None).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert!(errors[0].path.is_empty());
        assert_eq!(errors[0].message, style_error[0].message);
        assert_eq!(compile_property_expression_str(text, &spec, None).unwrap_err(), errors);
        assert_eq!(compile_filter_str(text, None).unwrap_err(), errors);
        assert_eq!(compile_filter_expression_str(text, None).unwrap_err(), errors);
    }

    // Run adversarial 100,000-level nesting on a tight 256 KiB stack to prove O(1) stack usage.
    #[cfg(not(target_arch = "wasm32"))]
    std::thread::Builder::new()
        .stack_size(256 << 10)
        .spawn(|| {
            let deep_arrays = format!("{}{}", "[".repeat(100_000), "]".repeat(100_000));
            let deep_objects = format!("{}{}{}", r#"{"a":"#.repeat(100_000), "0", "}".repeat(100_000));
            let unbalanced_deep = format!("{}{}", "]".repeat(500), "[".repeat(128));

            for payload in [&deep_arrays, &deep_objects, &unbalanced_deep] {
                check_json_error(payload, "127 levels of nesting");
            }
        })
        .unwrap()
        .join()
        .unwrap();

    // Brackets and escaped quotes inside string literals must not trigger the nesting check.
    let noisy_string = format!(r#"["literal", "{} \\\" {{{{[[[[]]]]}}}} \\"]"#, "[".repeat(500));
    let compiled_str = compile_expression_str(&noisy_string, &json!({"type": "string"}), None).unwrap();
    let expected_val: Json = serde_json::from_str(&noisy_string).unwrap();
    let compiled_val = compile_expression(&expected_val, &json!({"type": "string"}), None).unwrap();
    let ctx = EvalContext::default();
    assert_eq!(compiled_str.evaluate(&ctx).as_str(), compiled_val.evaluate(&ctx).as_str());

    // Exact boundary: depth 127 compiles and evaluates cleanly; depth 128 is rejected before serde_json.
    let depth_127 = nested_expression("+", 127).to_string();
    let depth_128 = nested_expression("+", 128).to_string();
    assert!(
        compile_expression_str(&depth_128, &json!({"type": "number"}), None).unwrap_err()[0].message.contains("127")
    );
    with_large_stack(move || {
        let expr = compile_expression_str(&depth_127, &json!({"type": "number"}), None).unwrap();
        assert_eq!(expr.try_evaluate(&EvalContext::at_zoom(1.0)).unwrap().as_f64(), Some(127.0));
    });

    // Malformed JSON reports a clean structure/parse error without panicking.
    let bad = r#"{"version": 8, "layers": ["#;
    check_json_error(bad, "Invalid JSON:");
    check_json_error("[1, 2", "Invalid JSON:");

    // Valid style and filter equivalence across all `*_str` entry points.
    let style_str = r#"{
        "version": 8,
        "sources": {"v": {"type": "vector", "tiles": ["https://example.invalid/{z}/{x}/{y}.pbf"]}},
        "layers": [
            {"id": "roads", "type": "line", "source": "v", "source-layer": "transportation",
             "filter": ["==", "class", "primary"],
             "paint": {"line-width": ["interpolate", ["linear"], ["zoom"], 0, 1, 10, 5]}}
        ]
    }"#;
    let strict = Style::parse_str(style_str).unwrap();
    let lenient = Style::parse_lenient_str(style_str).unwrap();
    let (with_ed, editor) = Style::parse_lenient_with_editor_str(style_str).unwrap();
    assert_eq!(strict.layers().len(), 1);
    assert_eq!(lenient.layers().len(), 1);
    assert_eq!(with_ed.layers().len(), 1);
    assert!(editor.is_some());
    assert_eq!(strict.layers()[0].paint("line-width").evaluate(&EvalContext::at_zoom(5.0)).as_f64(), Some(3.0));

    let f = feature(json!({"class": "primary"}));
    let fctx = EvalContext::new(&f);
    assert!(compile_filter_str(r#"["==", "class", "primary"]"#, None).unwrap().evaluate(&fctx).is_truthy());
    assert!(!compile_filter_expression_str(r#"["==", "class", "primary"]"#, None).unwrap().evaluate(&fctx).is_truthy());
    assert_eq!(
        compile_property_expression_str(
            r#"["interpolate", ["linear"], ["zoom"], 0, 1, 10, 5]"#,
            &json!({"type": "number", "property-type": "data-driven", "expression": {"interpolated": true, "parameters": ["zoom", "feature"]}}),
            None,
        )
        .unwrap()
        .evaluate(&EvalContext::at_zoom(5.0))
        .as_f64(),
        Some(3.0)
    );
}

#[test]
fn later_image_error_does_not_replay_an_earlier_lookup() {
    let expr = compile_expression(
        &json!(["coalesce", ["image", "pin"], ["image", ["concat", "x", ["get", "suffix"]]]]),
        &Json::Null,
        None,
    )
    .unwrap();
    let f = feature(json!({"suffix": "a".repeat(MAX_BUILT_STRING)}));
    let calls = std::sync::atomic::AtomicUsize::new(0);
    let lookup = |name: &str| {
        assert_eq!(name, "pin");
        calls.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 0
    };
    let ctx = EvalContext::new(&f).with_image_lookup(&lookup);
    let error = expr.try_evaluate(&ctx).unwrap_err();
    assert_eq!(error.path, "[2][1]");
    assert_eq!(calls.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[test]
fn single_image_success_queries_the_host_once() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let f = feature(json!({"id": 7}));
    for input in [
        json!(["image", ["concat", "pin-", ["get", "id"]]]),
        json!(["image", ["match", ["get", "id"], 7, "pin-7", "pin"]]),
    ] {
        let expr = compile_expression(&input, &Json::Null, None).unwrap();
        let calls = AtomicUsize::new(0);
        let lookup = |name: &str| {
            assert_eq!(name, "pin-7");
            calls.fetch_add(1, Ordering::Relaxed) == 0
        };
        let ctx = EvalContext::new(&f).with_image_lookup(&lookup);
        let Value::ResolvedImage(image) = expr.try_evaluate(&ctx).unwrap() else { panic!() };
        assert!(image.available);
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn second_level_filter_dispatch_reuses_moved_scratch_across_groups() {
    use ml_style_vm::{compile_filter, plan::FilterPlan};
    use std::sync::Arc;

    // Four top-level `class` groups, each with 16 `sub`-partitioned filters plus 2 fallback filters
    // that must remain in the parent group after second-level dispatch runs.
    let mut filters = Vec::new();
    for g in 0..4 {
        let class = format!("c{g}");
        for s in 0..16 {
            let sub = format!("s{s}");
            filters.push(Arc::new(
                compile_filter(&json!(["all", ["==", ["get", "class"], class], ["==", ["get", "sub"], sub]]), None)
                    .unwrap(),
            ));
        }
        filters.push(Arc::new(
            compile_filter(&json!(["all", ["==", ["get", "class"], class], [">", ["get", "rank"], 5]]), None).unwrap(),
        ));
        filters.push(Arc::new(
            compile_filter(&json!(["all", ["==", ["get", "class"], class], ["has", "extra"]]), None).unwrap(),
        ));
    }
    let plan = FilterPlan::new(&filters);
    let mut out = vec![false; filters.len()];
    for g in 0..4 {
        for (sub, rank, extra) in [("s0", 1, false), ("s15", 10, true), ("other", 10, false), ("other", 0, true)] {
            let f = feature(if extra {
                json!({"class": format!("c{g}"), "sub": sub, "rank": rank, "extra": 1})
            } else {
                json!({"class": format!("c{g}"), "sub": sub, "rank": rank})
            });
            let ctx = EvalContext::at_zoom(14.0).with_feature(&f);
            plan.evaluate(&ctx, &mut out).unwrap();
            let expected: Vec<bool> = filters.iter().map(|e| e.evaluate(&ctx).is_truthy()).collect();
            assert_eq!(out, expected, "mismatch for class=c{g} sub={sub} rank={rank} extra={extra}");
        }
    }
}

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
