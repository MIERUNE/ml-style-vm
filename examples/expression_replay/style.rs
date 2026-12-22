//! Compare semantics across migration. The two migrators can emit different expression trees.
use super::{
    diff::{self, Comparison, Difference},
    wire,
};
use ml_style_vm::style::{Severity, Style, migrate, validate};
use serde_json::{Value as J, json};

fn snapshot(doc: &J, layer: &str, paint: &str, cases: &[J]) -> Result<J, &'static str> {
    let errors: Vec<_> = validate(doc)
        .into_iter()
        .filter(|e| e.severity == Severity::Error)
        .map(|e| json!({"path":e.path,"message":e.message}))
        .collect();
    let compiled = Style::parse(doc);
    if !errors.is_empty() || compiled.is_err() {
        return Ok(json!({"valid":errors.is_empty(),"compiled":compiled.is_ok(),"errors":errors}));
    }
    let compiled = compiled.unwrap();
    let target = compiled.layers().iter().find(|l| l.id() == layer).ok_or("Unknown target layer")?;
    let prop = target.paint_properties().get(paint).ok_or("Unknown target paint property")?;
    let results = cases
        .iter()
        .map(|c| {
            wire::with_case(c, |ctx| {
                let matched = target.filter().is_none_or(|f| f.evaluate(ctx).is_truthy());
                json!({"filter":matched,"paint":wire::encode(&prop.evaluate(ctx))})
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(json!({"valid":true,"compiled":true,"results":results}))
}

pub(super) fn evaluate(req: &J) -> Result<J, &'static str> {
    let doc = &req["style"];
    if doc["version"] != 8
        || ["expression", "assertTrue", "globalState"].iter().any(|k| req.get(k).is_some())
        || req.get("expectValid").is_some_and(|v| !v.is_boolean())
    {
        return Err("Expected a v8 style with its own state and an optional boolean expectValid");
    }
    let layer = req["layer"].as_str().ok_or("Expected target layer id")?;
    let paint = req["paint"].as_str().ok_or("Expected target paint name")?;
    let cases = req["cases"].as_array().filter(|c| !c.is_empty()).ok_or("Expected a non-empty cases array")?;
    let before = snapshot(doc, layer, paint, cases)?;
    let mut report = json!({"status":"style","before":before});
    if before["valid"] != true || before["compiled"] != true {
        return Ok(report);
    }
    let mut migrated = doc.clone();
    let changes = migrate(&mut migrated);
    let mut twice = migrated.clone();
    migrate(&mut twice);
    report["idempotent"] = json!(migrated == twice);
    report["skipped"] = J::Array(changes.skipped.iter().map(|d| json!({"path":d.path, "reason":d.message})).collect());
    report["after"] = snapshot(&migrated, layer, paint, cases)?;
    report["migrated"] = migrated;
    Ok(report)
}

pub(super) fn compare(
    req: &J,
    rust: &J,
    js: &J,
    numbers: diff::Numbers,
) -> Result<Comparison, Box<dyn std::error::Error>> {
    if js["status"] != "style" {
        return Err(format!("Invalid JS style response: {js}").into());
    }
    let failure = |kind, case, rust, js| Comparison::Difference(Difference { kind, case, rust, js });
    let before = &rust["before"];
    let other = &js["before"];
    if before["valid"] != other["valid"] || req.get("expectValid").is_some_and(|expected| expected != &before["valid"])
    {
        return Ok(failure("style_validation", None, before.clone(), other.clone()));
    }
    if before["compiled"] != before["valid"] || (before["valid"] == true && other["compiled"] != true) {
        return Ok(failure("style_compile", None, before.clone(), other.clone()));
    }
    if before["valid"] == false {
        return Ok(Comparison::BothRejected);
    }
    if js.get("migrationError").is_some() {
        return Ok(failure("style_migration", None, rust["migrated"].clone(), js["migrationError"].clone()));
    }
    if rust["idempotent"] != true || js["idempotent"] != true {
        return Ok(failure("style_idempotence", None, rust["idempotent"].clone(), js["idempotent"].clone()));
    }
    for phase in ["before", "after"] {
        let (a, b) = (&rust[phase], &js[phase]);
        if a["valid"] != true || b["valid"] != true || a["compiled"] != true || b["compiled"] != true {
            return Ok(failure("style_migrated_compile", None, a.clone(), b.clone()));
        }
        for stage in [a, b] {
            let rows = stage["results"].as_array().ok_or("Missing style results")?;
            if rows.len() != req["cases"].as_array().unwrap().len() || rows.iter().any(diff::unsupported) {
                return Err("Invalid style result count or unsupported output type".into());
            }
        }
    }
    for i in 0..req["cases"].as_array().unwrap().len() {
        let (a, b) = (&before["results"][i], &other["results"][i]);
        let (x, y) = (&rust["after"]["results"][i], &js["after"]["results"][i]);
        let same = |l, r| diff::equivalent(l, r, false, numbers);
        let kind = if !same(a, b) {
            "style_original"
        } else if !same(a, x) && !same(b, y) {
            "style_both_drift"
        } else if !same(a, x) {
            "style_rust_drift"
        } else if !same(b, y) {
            "style_js_drift"
        } else if !same(x, y) {
            "style_migrated"
        } else {
            continue;
        };
        return Ok(failure(
            kind,
            Some(i),
            json!({"before":a,"after":x,"skipped":rust["skipped"]}),
            json!({"before":b,"after":y}),
        ));
    }
    Ok(Comparison::Match)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTROLS: &str = include_str!("../../docs/measurements/style-replay/controls.jsonl");
    const COMPOSITE: &str = include_str!("../../docs/measurements/style-replay/composite.jsonl");

    #[test]
    fn validation_and_compilation_agree_and_migration_preserves_values() {
        let widths = [[7., 3.], [0., 0.], [4., 1.], [3., 1.]];
        assert_eq!(CONTROLS.lines().count(), widths.len() + 2);
        for (i, row) in CONTROLS.lines().enumerate() {
            let req: J = serde_json::from_str(row).unwrap();
            let report = evaluate(&req).unwrap();
            assert_eq!(report["before"]["valid"], req["expectValid"]);
            assert_eq!(report["before"]["compiled"], req["expectValid"]);
            if i >= widths.len() {
                assert_eq!(compare(&req, &report, &report, diff::strict).unwrap(), Comparison::BothRejected);
                continue;
            }
            assert_eq!(report["idempotent"], true);
            assert_eq!(report["before"]["results"], report["after"]["results"]);
            let rows = &report["before"]["results"];
            for (j, expected) in widths[i].iter().enumerate() {
                assert_eq!(rows[j]["paint"]["v"].as_f64(), Some(*expected), "{req}");
            }
            if i == 1 || i == 2 {
                assert_eq!(rows[0]["filter"], true);
                assert_eq!(rows[1]["filter"], false);
            }
        }
    }

    #[test]
    fn matching_engines_cannot_mask_shared_drift_or_incomplete_results() {
        let req: J = serde_json::from_str(COMPOSITE).unwrap();
        let mut report = evaluate(&req).unwrap();
        assert_eq!(report["skipped"].as_array().unwrap().len(), 1);
        assert_eq!(report["migrated"], req["style"]);
        report["after"]["results"][1]["paint"]["v"] = json!(5.5);
        let Comparison::Difference(d) = compare(&req, &report, &report, diff::strict).unwrap() else {
            panic!("drift missing")
        };
        assert_eq!((d.kind, d.case), ("style_both_drift", Some(1)));
        report["after"]["results"] = json!([]);
        assert!(compare(&req, &report, &report, diff::strict).is_err());
    }

    #[test]
    #[ignore = "requires ML_STYLE_SPEC pointing at the pinned JS package"]
    fn live_oracle_identifies_the_composite_zoom_conversion() {
        let path = std::path::PathBuf::from(std::env::var_os("ML_STYLE_SPEC").expect("set ML_STYLE_SPEC"));
        let mut js = diff::Oracle::start(&path).unwrap();
        for line in CONTROLS.lines() {
            let req: J = serde_json::from_str(line).unwrap();
            let expected = if req["expectValid"] == true { Comparison::Match } else { Comparison::BothRejected };
            assert_eq!(js.check(&req).unwrap(), expected, "{line}");
        }
        let mut req: J = serde_json::from_str(COMPOSITE).unwrap();
        let Comparison::Difference(d) = js.check(&req).unwrap() else { panic!("expected a migration difference") };
        assert_eq!((d.kind, d.case), ("style_js_drift", Some(1)));
        assert_eq!(d.rust["before"]["paint"]["v"].as_f64(), Some(4.));
        assert_eq!(d.rust["after"]["paint"]["v"].as_f64(), Some(4.));
        assert_eq!(d.js["before"]["paint"]["v"].as_f64(), Some(4.));
        assert_eq!(d.js["after"]["paint"]["v"].as_f64(), Some(5.5));
        let report = diff::shrink(&req, d, |input| js.check(input)).unwrap();
        assert_eq!(report["input"]["cases"].as_array().unwrap().len(), 1);
        assert_eq!(report["input"]["cases"][0]["zoom"], 1);
        req["style"]["layers"][0]["paint"]["line-width"]["base"] = json!(1);
        assert_eq!(js.check(&req).unwrap(), Comparison::Match);
    }
}
