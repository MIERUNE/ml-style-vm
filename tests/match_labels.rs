use ml_style_vm::{EvalContext, Feature, Properties, Value, compile_expression};
use serde_json::{Value as Json, json};

#[test]
pub(crate) fn match_reports_the_first_invalid_branch() {
    for (expression, path, message) in [
        (json!(["match", ["get", "k"], [3, 1, 3, "s"], ["unknown"], 0]), "[2]", "Branch labels must be unique."),
        (json!(["match", ["get", "k"], ["x", "z"], 1, "x", ["unknown"], 0]), "[4]", "Branch labels must be unique."),
        (json!(["match", ["get", "k"], -0.0, 1, 0, 2, 0]), "[4]", "Branch labels must be unique."),
        (json!(["match", ["get", "k"], [3, "s", 3], 1, 0]), "[2]", "Expected number but found string instead."),
        (json!(["match", ["get", "k"], [1, 4, 2, 5], 1, 4, ["unknown"], 0]), "[4]", "Branch labels must be unique."),
        // The duplicate of 9 appears before the duplicate of 1 in the source.
        (json!(["match", 1, [9, 1], 0, [3, 9], 0, [1, "s"], 0, 0]), "[4]", "Branch labels must be unique."),
        (json!(["match", 1, [9, 1, 3, 9, false], 0, 0]), "[2]", "Branch labels must be unique."),
        (json!(["match", 1, [1, 4, 2, 3, 4], 0, 0]), "[2]", "Branch labels must be unique."),
        (json!(["match", 1, 1, 0, 2, ["coalesce"], [1, 1], 0, 0]), "[4]", "Expected at least one argument."),
        (json!(["match", 1, 1, ["coalesce"], [], 0, 0]), "[2]", "Expected at least one argument."),
        (json!(["match", 1, "s", 0, 1.5, 0, 0]), "[4]", "Numeric branch labels must be integer values."),
        (json!(["match", 1, "s", 0, 1, 0, 0]), "[4]", "Expected string but found number instead."),
        (json!(["match", 1, ["z", "m"], 0, "z", 0, ["m", 1], 0, 0]), "[4]", "Branch labels must be unique."),
        (
            json!(["match", ["get", "k"], ["c", "a", "d"], 1, "a", ["unknown"], 0]),
            "[4]",
            "Branch labels must be unique.",
        ),
    ] {
        let errors = compile_expression(&expression, &Json::Null, None).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].path, path);
        assert_eq!(errors[0].message, message);
    }
}

#[test]
pub(crate) fn interleaved_match_labels_keep_their_original_arms() {
    for strings in [false, true] {
        let label = |n: i64| if strings { json!(format!("k{n:02}")) } else { json!(n) };
        let group = |ns: [i64; 3]| ns.map(label);
        let input = json!([
            "match",
            ["get", "k"],
            group([1, 4, 6]),
            "a",
            group([3, 8, 0]),
            "b",
            group([2, 7, 5]),
            "c",
            "other"
        ]);
        let expr = compile_expression(&input, &Json::Null, None).unwrap();
        for (n, expected) in ["b", "a", "c", "b", "a", "c", "a", "c", "b", "other"].into_iter().enumerate() {
            let Value::Object(props) = Value::from_json(&json!({"k":label(n as i64)})) else { unreachable!() };
            let f = Feature::new(Properties::Object(props));
            assert_eq!(expr.evaluate(&EvalContext::new(&f)).as_str(), Some(expected));
        }
    }
}

#[test]
pub(crate) fn match_preserves_arm_mapping_after_sorting() {
    for strings in [false, true] {
        let label = |n: i64| if strings { json!(format!("x{n:04}")) } else { json!(n) };
        // A single inversion at the end and many inversions from the start.
        for labels in [(0..4096).map(label).collect::<Vec<_>>(), (0..4096).rev().map(label).collect()] {
            let input = json!(["match", ["get", "k"], labels, "many", label(-1), "one", "other"]);
            let expr = compile_expression(&input, &Json::Null, None).unwrap();
            for (n, expected) in [(-1, "one"), (0, "many"), (1753, "many"), (4095, "many"), (4096, "other")] {
                let Value::Object(props) = Value::from_json(&json!({"k":label(n)})) else { unreachable!() };
                let f = Feature::new(Properties::Object(props));
                assert_eq!(expr.evaluate(&EvalContext::new(&f)).as_str(), Some(expected));
            }
        }
    }
}

#[test]
pub(crate) fn match_sorts_large_groups_and_reports_the_earliest_duplicate() {
    for strings in [false, true] {
        let label = |n: usize| if strings { json!(format!("k{n:04}")) } else { json!(n) };
        let mut args = vec![json!("match"), json!(["get", "k"])];
        // 257 is prime, so every key occurs exactly once.
        let order: Vec<_> = (0..257).map(|i| (i * 113 + 251) % 257).collect();
        for (i, group) in order.chunks(11).enumerate() {
            args.push(Json::Array(group.iter().copied().map(label).collect()));
            args.push(json!(i));
        }
        args.push(json!(-1));
        let mut input = Json::Array(args);
        let expr = compile_expression(&input, &Json::Null, None).unwrap();
        for (i, n) in order.iter().enumerate() {
            let Value::Object(props) = Value::from_json(&json!({"k":label(*n)})) else { unreachable!() };
            let f = Feature::new(Properties::Object(props));
            assert_eq!(expr.evaluate(&EvalContext::new(&f)).as_f64(), Some((i / 11) as f64));
        }
        input[10][0] = label(order[0]);
        input[20][0] = label(order[1]);
        let errors = compile_expression(&input, &Json::Null, None).unwrap_err();
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].path, "[10]");
        assert_eq!(errors[0].message, "Branch labels must be unique.");
    }
}
