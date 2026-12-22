//! Classify a reduced witness, never just the presence of an operator.
use super::{
    diff::{self, Comparison, Oracle},
    wire,
};
use serde_json::{Value as J, json};
use std::error::Error;

fn prototype(v: &J) -> bool {
    matches!(v.as_str(), Some("__proto__" | "constructor" | "toString" | "hasOwnProperty" | "valueOf"))
}

fn prototype_label(v: &J) -> bool {
    prototype(v) || v.as_array().is_some_and(|labels| labels.iter().any(prototype))
}

// JS reports the path of the offending label. A special name in an unrelated
// match (or the fallback, or a literal) is not evidence for this diagnosis.
fn rejected_label(expr: &J, error: &J) -> Option<bool> {
    let mut cursor = expr;
    let mut path = error["key"].as_str()?.split_terminator(']').peekable();
    while let Some(part) = path.next() {
        let index = part.strip_prefix('[')?.parse::<usize>().ok()?;
        let args = cursor.as_array()?;
        if path.peek().is_none() {
            return Some(
                args.first()? == "match"
                    && index >= 2
                    && index % 2 == 0
                    && index < args.len() - 1
                    && prototype_label(args.get(index)?),
            );
        }
        cursor = args.get(index)?;
    }
    None
}

// Avoid labelling a discrepancy in an opaque round trip as the alpha bug.
fn translucent(arg: &J, req: &J, index: usize) -> bool {
    let mut probe = req.clone();
    probe["spec"] = J::Null;
    probe["expression"] = arg.clone();
    wire::evaluate(&probe)
        .is_ok_and(|result| result["results"][index]["ok"]["v"][3]["v"].as_f64().is_some_and(|a| a > 0. && a < 1.))
}

fn replace(expr: &mut J, req: &J, index: usize, lookup: bool) -> bool {
    let Some(args) = expr.as_array_mut() else { return false };
    match args.as_mut_slice() {
        [op, ..] if op == "literal" => return false,
        [op, key] if lookup && (op == "get" || op == "has" || op == "feature-state") && prototype(key) => {
            let case = &req["cases"][index];
            let properties = if op == "feature-state" { &case["featureState"] } else { &case["feature"]["properties"] };
            if properties.get(key.as_str().unwrap()).is_some() || properties.get("__absent__").is_some() {
                return false;
            }
            *key = json!("__absent__");
            return true;
        }
        [op, input, ..] if !lookup && op == "to-color" => match input.as_array().map(Vec::as_slice) {
            Some([op, color]) if op == "to-rgba" && translucent(input, req, index) => {
                *input = color.clone();
                return true;
            }
            Some([op, arg]) if op == "literal" || (op == "get" && arg.is_string()) => {
                let rgba = if op == "get" {
                    &req["cases"][index]["feature"]["properties"][arg.as_str().unwrap()]
                } else {
                    arg
                };
                if !rgba.as_array().is_some_and(|v| v.len() == 4) || !rgba[3].as_f64().is_some_and(|a| a > 0. && a < 1.)
                {
                    return false;
                }
                *input = json!(["rgba", rgba[0], rgba[1], rgba[2], rgba[3]]);
                return true;
            }
            _ => {}
        },
        _ => {}
    }
    let mut changed = false;
    for child in args.iter_mut().skip(1) {
        changed |= replace(child, req, index, lookup);
    }
    changed
}

pub(super) fn cause(report: &J, oracle: &mut Oracle) -> Result<Option<&'static str>, Box<dyn Error>> {
    let req = &report["input"];
    if req["assertTrue"] == true {
        return Ok(None);
    }
    let expr = &req["expression"];
    let error = &report["js"]["errors"][0];
    if report["kind"] == "parse"
        && report["rust"]["status"] == "ok"
        && report["js"]["errors"].as_array().is_some_and(|errors| errors.len() == 1)
        && error["message"] == "Branch labels must be unique."
        && rejected_label(expr, error) == Some(true)
    {
        return Ok(Some("match-label"));
    }
    let Some(index) = report["case"].as_u64().map(|i| i as usize) else { return Ok(None) };
    let props = &req["cases"][index]["feature"]["properties"];
    if report["kind"] == "exception"
        && report["js"]["exception"]["name"] == "TypeError"
        && report["js"]["exception"]["message"].as_str().is_some_and(|msg| msg.contains("null") && msg.contains("from"))
        && report["rust"]["runtime_error"].is_string()
        && req["spec"]["type"] == "projectionDefinition"
        && matches!(expr.as_array().map(Vec::as_slice), Some([op,k]) if op=="get" && k.is_string() && props[k.as_str().unwrap()].is_null())
    {
        return Ok(Some("projection-null"));
    }
    if !matches!(report["kind"].as_str(), Some("runtime" | "value" | "exception")) {
        return Ok(None);
    }
    // After removing only the suspected cause the Rust outcome must be
    // unchanged and both engines must agree. Otherwise keep the failure new.
    for (lookup, name) in [(true, "inherited-property"), (false, "rgba-array")] {
        let mut probe = req.clone();
        if replace(&mut probe["expression"], req, index, lookup)
            && wire::evaluate(&probe)?["results"][index] == report["rust"]
            && oracle.check(&probe)? == Comparison::Match
        {
            return Ok(Some(name));
        }
    }
    Ok(None)
}

// If a known discrepancy comes first, --new-only still needs to inspect the remaining cases.
pub fn classify(
    worker: &mut Oracle,
    input: &J,
    mut difference: diff::Difference,
    new_only: bool,
) -> Result<J, Box<dyn Error>> {
    let mut pending = std::borrow::Cow::Borrowed(input);
    loop {
        let case = difference.case;
        let mut report = diff::shrink(&pending, difference, |r| worker.check(r))?;
        let Some(cause) = cause(&report, worker)? else { return Ok(report) };
        report["known"] = json!(cause);
        if new_only
            && let Some(i) = case
            && i + 1 < pending["cases"].as_array().map_or(0, Vec::len)
        {
            pending.to_mut()["cases"].as_array_mut().unwrap().drain(..=i);
            if let Comparison::Difference(next) = worker.check(&pending)? {
                difference = next;
                continue;
            }
        }
        return Ok(report);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_rejected_label_counts() {
        let input = json!(["to-string", ["match", ["get", "x"], ["constructor", "road"], 2, "other", 3, 0]]);
        assert_eq!(rejected_label(&input, &json!({"key":"[1][2]"})), Some(true));
        assert_eq!(rejected_label(&input, &json!({"key":"[1][4]"})), Some(false));
        assert_eq!(rejected_label(&input, &json!({"key":"[1][1]"})), Some(false));
        assert_eq!(rejected_label(&input, &json!({"key":"[100][2]"})), None);
    }

    #[test]
    fn probes_preserve_own_values_literals_and_opaque_colors() {
        let input = json!({"cases":[{"feature":{"properties":{"constructor":null}}, "featureState":{"toString":3}}]});
        for mut expr in [
            json!(["get", "constructor"]),
            json!(["feature-state", "toString"]),
            json!(["literal", ["get", "__proto__"]]),
            json!(["to-color", ["literal", [255, 0, 0, 1]]]),
        ] {
            let original = expr.clone();
            assert!(!replace(&mut expr, &input, 0, true));
            assert!(!replace(&mut expr, &input, 0, false));
            assert_eq!(expr, original);
        }
    }
}
