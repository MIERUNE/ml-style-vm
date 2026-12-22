use super::{Comparison, Oracle, diff, serve, wire};
use serde_json::{Value as J, json};

#[test]
fn invalid_lines_do_not_shift_responses_and_errors_are_not_defaulted() {
    let input = r#"invalid
{"expression":["+"],"cases":[]}
{"expression":["does-not-exist"],"cases":[{}]}
{"expression":["number",["get","n"]],"spec":{"type":"number","default":3},"cases":[{},{"feature":{"properties":{"n":7}}}]}
"#;
    let mut out = Vec::new();
    serve(input.as_bytes(), &mut out).unwrap();
    let rows =
        String::from_utf8(out).unwrap().lines().map(|l| serde_json::from_str::<J>(l).unwrap()).collect::<Vec<_>>();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows[0]["status"], "input_error");
    assert_eq!(rows[1]["status"], "input_error");
    assert_eq!(rows[2]["status"], "parse_error");
    assert!(rows[3]["results"][0]["runtime_error"].is_string());
    assert_eq!(rows[3]["results"][1]["ok"]["v"].as_f64(), Some(7.));
}

#[test]
fn tags_preserve_numbers_strings_and_nulls_in_nested_values() {
    let req = json!({"expression":["get","a"],"cases":[{"feature":{"properties":{"a":[
        {"__special":"nan"}, {"__special":"inf"}, {"__special":"-inf"}, -0.0, 0, "-0", null,
        {"__special":"nan","other":1}
    ]}}}]});
    let result = wire::evaluate(&req).unwrap();
    let values = result["results"][0]["ok"]["v"].as_array().unwrap();
    assert_eq!(
        values.iter().map(|v| v["t"].as_str().unwrap()).collect::<Vec<_>>(),
        ["nan", "inf", "-inf", "-0", "num", "str", "null", "object"]
    );
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn generator_is_reproducible_and_covers_all_families() {
    let inputs: Vec<_> = super::generate::requests(32, 42, None).collect();
    assert!(super::generate::requests(32, 42, None).eq(inputs.clone()));
    for (i, req) in inputs.iter().enumerate() {
        assert_eq!(req["spec"]["type"], ["number", "string", "boolean", "color"][i % 4]);
        assert_eq!(wire::evaluate(req).unwrap()["results"].as_array().unwrap().len(), 4);
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn extended_generators_replay_the_same_six_contexts() {
    use super::{Generator, generate::requests};
    for mode in [Generator::Typed, Generator::Basic] {
        let inputs: Vec<_> = requests(32, 3, Some(mode)).collect();
        assert_eq!(inputs.len(), 32);
        assert!(requests(32, 3, Some(mode)).eq(inputs.iter().cloned()));
        assert!(!requests(32, 4, Some(mode)).eq(inputs.iter().cloned()));
        for input in &inputs {
            let req: J = serde_json::from_str(&input.to_string()).unwrap();
            assert_eq!(req["globalState"]["g"], 3);
            let cases = req["cases"].as_array().unwrap();
            assert_eq!(cases.len(), 6);
            for (i, case) in cases.iter().enumerate() {
                assert_eq!(case["zoom"], [0., 5.5][i / 3]);
                assert_eq!(case["feature"]["type"], 1 + i % 3);
                assert_eq!(case["featureState"]["fs"], 2.5);
            }
            assert!(cases[0]["feature"]["properties"]["z"].as_f64().unwrap().is_sign_negative());
            let output = wire::evaluate(&req).unwrap();
            if output["status"] == "ok" {
                assert_eq!(output["results"].as_array().unwrap().len(), 6);
            } else {
                assert_eq!(output["status"], "parse_error");
            }
        }
    }
}

// Each evaluator must satisfy the identity on its own, even if the other one has the same bug.
#[cfg(not(target_arch = "wasm32"))]
fn check_case_identity(mut eval: impl FnMut(&J) -> J) {
    for req in super::generate::requests(128, 42, None) {
        let mut wrapped = req.clone();
        wrapped["expression"] = json!(["case", ["has", "b"], req["expression"], req["expression"]]);
        let count = req["cases"].as_array().unwrap().len();
        let pair = diff::compare(&eval(&req), &eval(&wrapped), count).unwrap();
        assert_eq!(pair, Comparison::Match, "{req}");
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn identical_case_branches_preserve_results() {
    check_case_identity(|req| wire::evaluate(req).unwrap());
}

#[test]
fn shrinking_keeps_the_same_failure_including_when_cases_move() {
    let req =
        json!({"expression":["+",["get","n"],0],"cases":[{"zoom":9},{"zoom":8,"feature":{"properties":{"x":1}}}]});
    let check = |r: &J| {
        let cases = r["cases"].as_array().unwrap();
        let Some(case) = cases.iter().position(|c| c["zoom"].as_u64() == Some(8)) else { return Ok(Comparison::Match) };
        let expr = &r["expression"];
        let (kind, js) = if expr.is_string() {
            ("parse", json!("different failure"))
        } else if expr.is_number() {
            ("value", json!(42))
        } else {
            ("value", json!(1))
        };
        Ok(Comparison::Difference(diff::Difference { kind, case: Some(case), rust: json!(0), js }))
    };
    let Comparison::Difference(d) = check(&req).unwrap() else { panic!() };
    let report = diff::shrink(&req, d, check).unwrap();
    assert_eq!(report["input"], json!({"expression":["get","n"],"cases":[{"zoom":8}]}));
    assert_eq!(report["case"], 0);
}

/// Reduce, check that the report replays, and return it with its known cause.
fn check_reduction(js: &mut Oracle, req: &J, failure: diff::Difference) -> (J, Option<&'static str>) {
    let kind = failure.kind;
    let report = diff::shrink(req, failure, |candidate| js.check(candidate)).unwrap();
    let Comparison::Difference(replayed) = js.check(&report["input"]).unwrap() else { panic!("lost difference") };
    assert_eq!(replayed.kind, kind);
    assert_eq!(replayed.rust, report["rust"]);
    assert_eq!(replayed.js, report["js"]);
    let cause = super::known::cause(&report, js).unwrap();
    (report["input"].clone(), cause)
}

#[test]
#[ignore = "requires ML_STYLE_SPEC pointing at the pinned JS package"]
fn live_oracle_replays_controls_and_compares_typed_values() {
    let path = std::path::PathBuf::from(std::env::var_os("ML_STYLE_SPEC").expect("set ML_STYLE_SPEC"));
    let mut js = Oracle::start(&path).unwrap();
    #[cfg(not(target_arch = "wasm32"))]
    check_case_identity(|req| js.query(req).unwrap());
    for request in [
        json!({"expression":["get","n"],"cases":[{"feature":{"properties":{"n":-0.0}}},{},{"feature":{"properties":{"n":{"__special":"inf"}}}}]}),
        json!({"expression":["number",["get","missing"]],"spec":{"type":"number","default":42},"cases":[{}]}),
        json!({"expression":["format","東京",{"text-color":"red","font-scale":1.25}],"spec":{"type":"formatted"},"cases":[{}]}),
        json!({"expression":["image","pin"],"spec":{"type":"resolvedImage"},"cases":[{"availableImages":["pin"]},{}]}),
        json!({"expression":["+",["number",["global-state","n"]],["number",["feature-state","x"]]],"globalState":{"n":4},"cases":[{"featureState":{"x":2}}]}),
    ] {
        assert_eq!(js.check(&request).unwrap(), Comparison::Match, "{request}");
    }
    let controls = include_str!("../../docs/measurements/expression-replay/controls.jsonl");
    assert_eq!(controls.lines().count(), 3);
    let causes = ["rgba-array", "match-label", "projection-null"];
    for ((line, expected), cause) in controls.lines().zip(["value", "parse", "exception"]).zip(causes) {
        let req: J = serde_json::from_str(line).unwrap();
        let Comparison::Difference(diff) = js.check(&req).unwrap() else { panic!("missing difference for {req}") };
        assert_eq!(diff.kind, expected);
        let (reduced, known) = check_reduction(&mut js, &req, diff);
        assert!(reduced.to_string().len() < req.to_string().len());
        assert_eq!(known, Some(cause), "{req}");
    }
}

#[test]
#[ignore = "requires ML_STYLE_SPEC pointing at the pinned JS package"]
fn a_shared_counterexample_survives_reduction_without_changing_the_predicate() {
    let path = std::path::PathBuf::from(std::env::var_os("ML_STYLE_SPEC").expect("set ML_STYLE_SPEC"));
    let mut js = Oracle::start(&path).unwrap();
    let probe = include_str!("../../docs/measurements/expression-replay/search-progress.jsonl");
    let mut req: J = serde_json::from_str(probe).unwrap();
    let Comparison::Difference(failure) = js.check(&req).unwrap() else { panic!("expected a shared failure") };
    assert_eq!(failure.kind, "property");
    assert_eq!(failure.case, Some(1));
    let report = diff::shrink(&req, failure, |r| js.check(r)).unwrap();
    assert_eq!(report["input"]["expression"], req["expression"]);
    assert_eq!(report["input"]["cases"], json!([req["cases"][1]]));
    assert_eq!(report["rust"]["ok"]["v"], false);
    assert_eq!(report["js"]["ok"]["v"], false);
    req["assertTrue"] = json!(false);
    assert_eq!(js.check(&req).unwrap(), Comparison::Match);
    for expression in [json!(1), json!(["number", ["get", "missing"]]), json!(["unknown"])] {
        let invalid = json!({"expression":expression, "assertTrue":true, "cases":[{}]});
        let Comparison::Difference(d) = js.check(&invalid).unwrap() else { panic!("invalid assertion passed") };
        assert_eq!(d.kind, "property_error");
    }
}

#[test]
#[ignore = "requires ML_STYLE_SPEC pointing at the pinned JS package"]
fn extended_controls_replay_without_suppressing_numeric_text() {
    let path = std::path::PathBuf::from(std::env::var_os("ML_STYLE_SPEC").expect("set ML_STYLE_SPEC"));
    let mut js = Oracle::start(&path).unwrap();
    let controls = include_str!("../../docs/measurements/expression-replay/edge-cases.jsonl");
    let expected = [
        ("value", Some("inherited-property")),
        ("value", Some("inherited-property")),
        ("parse", Some("match-label")),
        ("value", Some("rgba-array")),
        ("value", None),
        ("value", None),
    ];
    assert_eq!(controls.lines().count(), expected.len());
    for (i, (line, (kind, cause))) in controls.lines().zip(expected).enumerate() {
        let req: J = serde_json::from_str(line).unwrap();
        let failure = match js.check(&req).unwrap() {
            Comparison::Difference(d) => d,
            // The last two inputs depend on the host math libraries.
            Comparison::Match if i >= 4 => continue,
            _ => panic!("missing difference for {req}"),
        };
        assert_eq!(failure.kind, kind);
        assert_eq!(check_reduction(&mut js, &req, failure).1, cause, "{req}");
    }
}

#[test]
#[ignore = "requires ML_STYLE_SPEC pointing at the pinned JS package"]
fn known_cases_are_checked_and_new_cases_remain_visible() {
    let path = std::path::PathBuf::from(std::env::var_os("ML_STYLE_SPEC").expect("set ML_STYLE_SPEC"));
    let mut js = Oracle::start(&path).unwrap();
    for op in ["get", "has"] {
        let req = json!({"expression":[op,"constructor"],"cases":[{}]});
        let Comparison::Difference(d) = js.check(&req).unwrap() else { panic!("expected inherited property") };
        let r = super::known::classify(&mut js, &req, d, false).unwrap();
        assert_eq!(r["known"], "inherited-property");
        let own = json!({"expression":[op,"constructor"],"cases":[{"feature":{"properties":{"constructor":"rail"}}}]});
        assert_eq!(js.check(&own).unwrap(), Comparison::Match);
    }
    for (expr, label) in [
        (json!(["to-string", ["feature-state", "constructor"]]), "inherited-property"),
        (json!(["to-color", ["get", "color"]]), "rgba-array"),
        (json!(["to-color", ["literal", [255, 0, 0, 0.5]]]), "rgba-array"),
    ] {
        let req = json!({"expression": expr, "cases":[{"feature":{"properties":{"color":[255,0,0,0.5]}}}]});
        let Comparison::Difference(d) = js.check(&req).unwrap() else { panic!("no difference: {req}") };
        let report = super::known::classify(&mut js, &req, d, true).unwrap();
        assert_eq!(report["known"], label, "{report}");
    }
    // The second context has an unrelated Unicode difference. The first must not mask it.
    let req = json!({"expression":["case",["has","first"],["to-boolean",["get","__proto__"]],
        ["==",["length",["split","😀",""]],1]],"cases":[{"feature":{"properties":{"first":true}}},{}]});
    for new_only in [false, true] {
        let Comparison::Difference(d) = js.check(&req).unwrap() else { panic!("no difference") };
        let r = super::known::classify(&mut js, &req, d, new_only).unwrap();
        assert_eq!(r.get("known").is_none(), new_only);
        assert_eq!(r["rust"]["ok"]["v"], new_only);
    }
}

#[test]
#[cfg(not(target_arch = "wasm32"))]
fn legacy_generators_are_reproducible_and_cover_their_inputs() {
    use super::{Generator, generate::requests};
    for (mode, name) in [
        (Generator::Filter, "filter"),
        (Generator::Function, "function"),
        (Generator::FunctionConvert, "function-convert"),
    ] {
        let inputs: Vec<_> = requests(64, 3, Some(mode)).collect();
        assert!(requests(64, 3, Some(mode)).eq(inputs.iter().cloned()));
        assert!(!requests(64, 4, Some(mode)).eq(inputs.iter().cloned()));
        for req in &inputs {
            assert_eq!(req["mode"], name);
            let output = wire::evaluate(req).unwrap();
            assert!(output["status"] == "ok" || output["status"] == "parse_error", "{req}: {output}");
        }
    }
    let text = |mode| requests(2000, 1, Some(mode)).map(|r| r.to_string()).collect::<String>();
    let filters = text(Generator::Filter);
    for needle in [
        r#"["==""#,
        r#"["!=""#,
        r#"["<""#,
        r#"[">""#,
        r#"["<=""#,
        r#"[">=""#,
        r#"["in""#,
        r#"["!in""#,
        r#"["has""#,
        r#"["!has""#,
        r#"["all""#,
        r#"["any""#,
        r#"["none""#,
        r#"["all"]"#,
        r#""$type""#,
        r#""$id""#,
        r#""__proto__""#,
        r#""constructor""#,
        r#""toString""#,
        r#""hasOwnProperty""#,
    ] {
        assert!(filters.contains(needle), "{needle}");
    }
    let functions = text(Generator::Function);
    for needle in [
        r#""type":"exponential""#,
        r#""type":"interval""#,
        r#""type":"categorical""#,
        r#""type":"identity""#,
        r#""base":"#,
        r#""default":"#,
        r#""colorSpace":"lab""#,
        r#""colorSpace":"hcl""#,
        r#""colorSpace":"rgb""#,
        r#"{"zoom":"#,
        r#""property":"paint.line-dasharray""#,
        r#""property":"layout.text-field""#,
        r#""property":"layout.icon-image""#,
        r#""property":"layout.visibility""#,
        r#"[true,"#,
        r#"["road","#,
    ] {
        assert!(functions.contains(needle), "{needle}");
    }
}

#[test]
#[ignore = "requires ML_STYLE_SPEC pointing at the pinned JS package"]
fn legacy_controls_replay_with_their_known_causes() {
    let path = std::path::PathBuf::from(std::env::var_os("ML_STYLE_SPEC").expect("set ML_STYLE_SPEC"));
    let mut js = Oracle::start(&path).unwrap();
    let controls = include_str!("../../docs/measurements/expression-replay/legacy-controls.jsonl");
    // `None` marks inputs that used to differ and now agree, including joint rejection.
    let expected = [
        Some(("value", Some("inherited-property"))),
        Some(("parse", Some("filter-arity"))),
        Some(("parse", Some("categorical-label"))),
        Some(("value", Some("inherited-property"))),
        Some(("value", Some("inherited-enum"))),
        Some(("value", Some("undefined-result"))),
        Some(("parse", Some("positive-base"))),
        Some(("parse", Some("color-space-type"))),
        Some(("parse", Some("array-minimum"))),
        Some(("value", Some("formatted-string"))),
        Some(("runtime", Some("enum-value"))),
        // Fixed: `$id` ordering against null and identity array strings.
        None,
        None,
        // Fixed: identity images ignore the default for an empty name. Composite arrays keep
        // the lower stop where Style Spec JS returns NaN.
        None,
        Some(("value", Some("composite-array-step"))),
        Some(("value", Some("composite-array-step"))),
        // Fixed: identity functions validate `base`.
        None,
    ];
    assert_eq!(controls.lines().count(), expected.len());
    for (line, expected) in controls.lines().zip(expected) {
        let req: J = serde_json::from_str(line).unwrap();
        let comparison = js.check(&req).unwrap();
        let Some((kind, cause)) = expected else {
            assert!(matches!(comparison, Comparison::Match | Comparison::BothRejected), "{req}: {comparison:?}");
            continue;
        };
        let Comparison::Difference(failure) = comparison else { panic!("missing difference for {req}") };
        assert_eq!(failure.kind, kind, "{req}");
        assert_eq!(check_reduction(&mut js, &req, failure).1, cause, "{req}");
    }
}
