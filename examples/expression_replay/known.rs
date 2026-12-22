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

// Legacy filter operators whose first argument names a feature property.
fn legacy_key_operator(op: &J) -> bool {
    matches!(op.as_str(), Some("==" | "!=" | "<" | ">" | "<=" | ">=" | "in" | "!in" | "has" | "!has"))
}

fn own(case: &J, key: &str) -> bool {
    case["feature"]["properties"].get(key).is_some()
}

// Rename inherited JS names read as feature properties, unless the feature has its own value.
fn rename_filter_keys(filter: &mut J, case: &J) -> bool {
    let Some(args) = filter.as_array_mut() else { return false };
    match args.as_mut_slice() {
        [op, key, ..] if legacy_key_operator(op) && prototype(key) => {
            if own(case, key.as_str().unwrap()) || own(case, "__absent__") {
                return false;
            }
            *key = json!("__absent__");
            true
        }
        [op, ..] if matches!(op.as_str(), Some("all" | "any" | "none")) => {
            let mut changed = false;
            for child in args.iter_mut().skip(1) {
                changed |= rename_filter_keys(child, case);
            }
            changed
        }
        _ => false,
    }
}

// Add the null that Rust assumes for a legacy comparison without a value.
fn complete_comparisons(filter: &mut J) -> bool {
    let Some(args) = filter.as_array_mut() else { return false };
    match args.first().and_then(J::as_str) {
        Some("==" | "!=" | "<" | ">" | "<=" | ">=") if args.len() == 2 && args[1].is_string() => {
            args.push(J::Null);
            true
        }
        Some("all" | "any" | "none") => {
            let mut changed = false;
            for child in args.iter_mut().skip(1) {
                changed |= complete_comparisons(child);
            }
            changed
        }
        _ => false,
    }
}

// After a substitution removes one cause, the engines must agree or differ only by another
// confirmed cause. Each step removes a cause, so the recursion terminates.
fn resolved(probe: &J, oracle: &mut Oracle) -> Result<bool, Box<dyn Error>> {
    Ok(match oracle.check(probe)? {
        Comparison::Match => true,
        Comparison::BothRejected => false,
        Comparison::Difference(d) => {
            let report = json!({"input":probe,"kind":d.kind,"case":d.case,"rust":d.rust,"js":d.js});
            cause(&report, oracle)?.is_some()
        }
    })
}

fn same_rust_results(probe: &J, req: &J) -> Result<bool, Box<dyn Error>> {
    Ok(wire::evaluate(probe)?["results"] == wire::evaluate(req)?["results"])
}

fn filter_cause(report: &J, oracle: &mut Oracle) -> Result<Option<&'static str>, Box<dyn Error>> {
    let req = &report["input"];
    let mut probe = req.clone();
    if report["kind"] == "parse"
        && report["rust"]["status"] == "ok"
        && report["js"]["errors"].as_array().is_some_and(|errors| {
            errors.iter().all(|e| e["message"].as_str().is_some_and(|m| m.contains("'undefined' value invalid")))
        })
        && complete_comparisons(&mut probe["expression"])
        && same_rust_results(&probe, req)?
        && resolved(&probe, oracle)?
    {
        return Ok(Some("filter-arity"));
    }
    let Some(index) = report["case"].as_u64().map(|i| i as usize) else { return Ok(None) };
    let case = &req["cases"][index];
    let mut probe = req.clone();
    let renamed =
        rename_filter_keys(&mut probe["expression"], case) | replace(&mut probe["expression"], req, index, true);
    if report["kind"] == "value"
        && renamed
        && wire::evaluate(&probe)?["results"][index] == report["rust"]
        && oracle.query(&probe)?["results"][index] != report["js"]
        && resolved(&probe, oracle)?
    {
        return Ok(Some("inherited-property"));
    }
    Ok(None)
}

static REFERENCE: std::sync::LazyLock<J> = std::sync::LazyLock::new(|| {
    serde_json::from_str(include_str!("../../reference/v8.json")).expect("bundled reference")
});

// Replace negative numbers inside array outputs (stop outputs, the default or a constant) with zero.
fn clamp_array_elements(value: &mut J) -> bool {
    fn clamp(output: &mut J) -> bool {
        let Some(items) = output.as_array_mut() else { return false };
        let mut changed = false;
        for item in items.iter_mut().filter(|n| n.as_f64().is_some_and(|n| n < 0.)) {
            *item = json!(0);
            changed = true;
        }
        changed
    }
    if value.is_array() {
        return clamp(value);
    }
    let mut changed = value.get_mut("default").is_some_and(clamp);
    for stop in value.get_mut("stops").and_then(J::as_array_mut).into_iter().flatten() {
        changed |= stop.get_mut(1).is_some_and(clamp);
    }
    changed
}

// A valid fallback for a property without a default value in the reference.
fn sample_default(req: &J) -> Option<J> {
    let (layer, section, name) = wire::property_path(req).ok()?;
    let spec = &REFERENCE[format!("{section}_{layer}")][name];
    if spec.get("default").is_some() {
        return None;
    }
    Some(match (spec["type"].as_str()?, spec["value"].as_str()) {
        ("color", _) => json!("red"),
        ("resolvedImage" | "string" | "formatted", _) => json!("x"),
        ("number", _) => json!(1),
        ("array", Some("number")) => json!([1]),
        _ => return None,
    })
}

// A wire item that is NaN, or a string that printed one.
fn not_a_number(item: &J) -> bool {
    item["t"] == "nan" || item["v"].as_str().is_some_and(|v| v.contains("NaN"))
}

fn function_cause(report: &J, oracle: &mut Oracle) -> Result<Option<&'static str>, Box<dyn Error>> {
    let req = &report["input"];
    let function = &req["expression"];
    // Style Spec validation tracks categorical labels in a plain object.
    if report["kind"] == "parse"
        && report["rust"]["status"] == "ok"
        && report["js"]["errors"].as_array().is_some_and(|errors| {
            errors
                .iter()
                .all(|e| e["message"].as_str().is_some_and(|m| m.ends_with("stop domain values must be unique")))
        })
        && let Some(stops) = function["stops"].as_array()
    {
        let mut probe = req.clone();
        let mut changed = false;
        for (i, stop) in probe["expression"]["stops"].as_array_mut().unwrap().iter_mut().enumerate() {
            let label = if stop[0].is_object() { &mut stop[0]["value"] } else { &mut stop[0] };
            if prototype(label) {
                *label = json!(format!("__label{i}__"));
                changed = true;
            }
        }
        if changed
            && stops.len() == probe["expression"]["stops"].as_array().unwrap().len()
            && wire::evaluate(&probe)?["status"] == "ok"
            && resolved(&probe, oracle)?
        {
            return Ok(Some("categorical-label"));
        }
        return Ok(None);
    }
    // Rust validation rejects base 0 and color spaces of other property types on purpose.
    // Dropping the field must make the engines agree. For a color space, JS must not change.
    if report["kind"] == "parse"
        && report["js"]["status"] == "ok"
        && let Some(errors) = report["rust"]["errors"].as_array()
    {
        for (field, message, name) in [
            ("base", "Expected a positive numeric base.", "positive-base"),
            ("colorSpace", "Expected a color space for a color property.", "color-space-type"),
        ] {
            // Other errors must be explained by the residual check.
            let only = errors.iter().any(|e| e["message"] == message);
            let expected = if field == "base" { function[field] == json!(0) } else { function.get(field).is_some() };
            if only && expected {
                let mut probe = req.clone();
                probe["expression"].as_object_mut().unwrap().shift_remove(field);
                if (field == "base" || oracle.query(&probe)? == report["js"]) && resolved(&probe, oracle)? {
                    return Ok(Some(name));
                }
            }
        }
        // Rust applies a property minimum to array elements. Style Spec JS validates
        // elements against the element type only (validate_array.ts).
        if errors.iter().any(|e| e["message"].as_str().is_some_and(|m| m.ends_with("violates the minimum of 0.")))
            && let Some(mut probe) = Some(req.clone())
            && clamp_array_elements(&mut probe["expression"])
            && resolved(&probe, oracle)?
        {
            return Ok(Some("array-minimum"));
        }
        return Ok(None);
    }
    let Some(index) = report["case"].as_u64().map(|i| i as usize) else { return Ok(None) };
    if !matches!(report["kind"].as_str(), Some("runtime" | "value" | "exception")) {
        return Ok(None);
    }
    let case = &req["cases"][index];
    // Rust reports an unknown enum string at the root. Style Spec JS returns it unchecked.
    if report["kind"] == "runtime"
        && let Some(found) = report["js"]["ok"]["v"].as_str()
        && report["js"]["ok"]["t"] == "str"
        && let Ok((layer, section, name)) = wire::property_path(req)
        && let Some(values) = REFERENCE[format!("{section}_{layer}")][name]["values"].as_object()
        && !values.contains_key(found)
        && report["rust"]["runtime_error"].as_str().is_some_and(|m| {
            m.starts_with("Expected value to be one of") && m.ends_with(&format!("but found {found:?} instead."))
        })
    {
        return Ok(Some("enum-value"));
    }
    // Style Spec JS checks identity enum values with `spec.values[input]`, which sees Object.prototype.
    if report["kind"] == "value"
        && function["type"] == "identity"
        && let Some(key) = function["property"].as_str()
        && prototype(&case["feature"]["properties"][key])
    {
        let mut probe = req.clone();
        probe["cases"][index]["feature"]["properties"][key] = json!("__absent__");
        if wire::evaluate(&probe)?["results"][index] == report["rust"]
            && oracle.query(&probe)?["results"][index] != report["js"]
            && resolved(&probe, oracle)?
        {
            return Ok(Some("inherited-enum"));
        }
    }
    if let Some(key) = function["property"].as_str().filter(|k| prototype(&json!(k)))
        && !own(case, key)
        && !own(case, "__absent__")
    {
        let mut probe = req.clone();
        probe["expression"]["property"] = json!("__absent__");
        // The JS result must change. Otherwise the name was not the cause.
        if wire::evaluate(&probe)?["results"][index] == report["rust"]
            && oracle.query(&probe)?["results"][index] != report["js"]
            && resolved(&probe, oracle)?
        {
            return Ok(Some("inherited-property"));
        }
    }
    // A Style Spec function can return a plain string for a formatted property. GL JS wraps it
    // with Formatted.factory before use. Compare with the single section that would produce.
    if report["kind"] == "value"
        && report["js"]["ok"]["t"] == "str"
        && report["rust"]["ok"]["t"] == "formatted"
        && wire::property_path(req)
            .is_ok_and(|(layer, section, name)| REFERENCE[format!("{section}_{layer}")][name]["type"] == "formatted")
    {
        let text = &report["js"]["ok"]["v"];
        let section =
            json!({"text":text,"image":null,"scale":null,"fontStack":null,"textColor":null,"verticalAlign":null});
        if report["rust"]["ok"]["sections"] == json!([section]) {
            return Ok(Some("formatted-string"));
        }
    }
    // Composite functions blend zoom stops even for arrays that cannot blend, and Style Spec
    // JS returns NaN items or strings such as "ANaN". Rust keeps the lower stop. Dropping the
    // zoom stops above the lower one removes the blend: both engines then read that stop.
    if report["kind"] == "value"
        && req["mode"] == "function"
        && let Some(stops) = function["stops"].as_array()
        && stops.first().is_some_and(|s| s[0].is_object())
        && report["js"]["ok"]["v"].as_array().is_some_and(|items| items.iter().any(not_a_number))
        && report["rust"]["ok"]["v"].as_array().is_some_and(|items| !items.iter().any(not_a_number))
        && let Some(zoom) = case.get("zoom").map_or(Some(0.0), J::as_f64)
        && let Some(lower) = stops.iter().filter_map(|s| s[0]["zoom"].as_f64()).filter(|z| *z <= zoom).reduce(f64::max)
    {
        let mut probe = req.clone();
        let kept = stops.iter().filter(|s| s[0]["zoom"].as_f64().is_some_and(|z| z <= lower)).cloned();
        probe["expression"]["stops"] = J::Array(kept.collect());
        if probe["expression"]["stops"].as_array().unwrap().len() < stops.len()
            && wire::evaluate(&probe)?["results"][index] == report["rust"]
            && resolved(&probe, oracle)?
        {
            return Ok(Some("composite-array-step"));
        }
    }
    // Without any default, a Style Spec function returns undefined where Rust returns null.
    if report["kind"] == "value"
        && report["js"]["ok"]["t"] == "undefined"
        && report["rust"]["ok"]["t"] == "null"
        && function.get("default").is_none()
        && let Some(default) = sample_default(req)
    {
        let mut probe = req.clone();
        probe["expression"]["default"] = default.clone();
        // The null must become the supplied default, now in both engines.
        let rust = wire::evaluate(&probe)?;
        if rust["results"][index]["ok"].get("t").is_some_and(|t| t != "null") && resolved(&probe, oracle)? {
            return Ok(Some("undefined-result"));
        }
    }
    Ok(None)
}

// Keep a path to each bound so a probe changes just one occurrence in
// the full expression, including any surrounding string operations.
fn slice_bounds(expr: &J, path: &str, bounds: &mut Vec<String>) {
    let Some(args) = expr.as_array() else { return };
    if args.first().is_none_or(|op| !op.is_string() || op == "literal") {
        return;
    }
    for (i, arg) in args.iter().enumerate().skip(1) {
        if arg.is_array() {
            let child = format!("{path}/{i}");
            slice_bounds(arg, &child, bounds);
            if args[0] == "slice" && matches!(i, 2 | 3) {
                bounds.push(child);
            }
        }
    }
}

// A one-ULP difference at an integer can change a slice index directly,
// or flip the sign of (-Infinity)^x. Require both engines to reproduce
// both original outcomes when given the same explicit angles.
fn slice_angle_rounding(
    report: &J,
    index: usize,
    mut evaluate: impl FnMut(&J) -> Result<J, Box<dyn Error>>,
    mut query: impl FnMut(&J) -> Result<J, Box<dyn Error>>,
) -> Result<bool, Box<dyn Error>> {
    let req = &report["input"];
    let mut bounds = Vec::new();
    slice_bounds(&req["expression"], "/expression", &mut bounds);
    let operand = |response: J| response["results"][index]["ok"]["v"].as_f64();
    for path in bounds {
        let bound = req.pointer(&path).unwrap();
        let power = bound[0] == "^";
        let angle = if power { &bound[2] } else { bound };
        if angle[0] != "acos" {
            continue;
        }
        let mut probe = req.clone();
        probe["spec"] = J::Null;
        if power {
            probe["expression"] = bound[1].clone();
            if evaluate(&probe)?["results"][index]["ok"]["t"] != "-inf"
                || query(&probe)?["results"][index]["ok"]["t"] != "-inf"
            {
                continue;
            }
        }
        // Check the input before the trig operations to rule out earlier
        // differences in lookup, arithmetic or coercion.
        let arg = &angle[1];
        probe["expression"] = if arg[0] == "cos" { arg[1].clone() } else { arg.clone() };
        let (Some(a), Some(b)) = (operand(evaluate(&probe)?), operand(query(&probe)?)) else { continue };
        if a.to_bits() != b.to_bits() {
            continue;
        }
        probe["expression"] = angle.clone();
        let (Some(rust), Some(js)) = (operand(evaluate(&probe)?), operand(query(&probe)?)) else { continue };
        let boundary = if power { rust == 1. || js == 1. } else { rust.trunc() != js.trunc() };
        if !boundary || rust.to_bits().abs_diff(js.to_bits()) != 1 {
            continue;
        }
        // Normalize the JSON spelling of numbers (2 versus 2.0) with
        // bit-exact comparison, including inside arrays.
        let exact = |a: &J, b: &J| diff::equivalent(a, b, false, |x, y, _| x.to_bits() == y.to_bits());
        let mut fixed = req.clone();
        let mut replay = |value, expected: &J| -> Result<bool, Box<dyn Error>> {
            let slot = fixed.pointer_mut(&path).unwrap();
            let slot = if power { &mut slot[2] } else { slot };
            *slot = json!(value);
            Ok(exact(&evaluate(&fixed)?["results"][index], expected)
                && exact(&query(&fixed)?["results"][index], expected))
        };
        if replay(rust, &report["rust"])? && replay(js, &report["js"])? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn cause(report: &J, oracle: &mut Oracle) -> Result<Option<&'static str>, Box<dyn Error>> {
    let req = &report["input"];
    if req["assertTrue"] == true {
        return Ok(None);
    }
    match req["mode"].as_str() {
        Some("filter") => return filter_cause(report, oracle),
        Some("function" | "function-convert") => return function_cause(report, oracle),
        _ => {}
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
    if report["kind"] == "value"
        && slice_angle_rounding(report, index, |probe| Ok(wire::evaluate(probe)?), |probe| oracle.query(probe))?
    {
        return Ok(Some("slice-angle-rounding"));
    }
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

    // Control only the angle probe. Both forced replays run the real VM.
    fn engine(angle: f64) -> impl FnMut(&J) -> Result<J, Box<dyn Error>> {
        move |req| {
            if req["expression"][0] == "acos" {
                return Ok(json!({"results":[{"ok":{"t":"num","v":angle}}]}));
            }
            Ok(wire::evaluate(req)?)
        }
    }

    #[test]
    fn slice_rounding_inside_string_expression() {
        let slice = json!(["slice", ["typeof", ["get", "n"]], ["acos", ["cos", ["get", "k", ["get", "obj"]]]]]);
        let mut report = json!({
            "input":{"expression":["upcase",slice],"cases":[{"feature":{"properties":{"n":0,"obj":{"k":1}}}}]},
            "rust":{"ok":{"t":"str","v":"NUMBER"}},
            "js":{"ok":{"t":"str","v":"UMBER"}}
        });
        let matches = |report: &J| slice_angle_rounding(report, 0, engine(1_f64.next_down()), engine(1.)).unwrap();
        assert!(matches(&report));
        // Only the second slice contributes. Replacing every angle at once would change the prefix.
        report["input"]["expression"] = json!(["concat", ["slice", "N", ["acos", ["cos", 0]]], ["upcase", slice]]);
        report["rust"]["ok"]["v"] = json!("NNUMBER");
        report["js"]["ok"]["v"] = json!("NUMBER");
        assert!(matches(&report));
        report["js"]["ok"]["v"] = json!("UMBER");
        assert!(!matches(&report));

        report["input"]["expression"] = json!(["literal", slice]);
        assert!(!slice_angle_rounding(&report, 0, |_| panic!("probed literal"), |_| panic!("probed literal")).unwrap());
    }

    #[test]
    fn slice_rounding_in_formatted_text_end_index() {
        // The formatted expression from #147 differs by a single space at the end bound.
        let input = json!({
            "expression":["format",["slice","   ",["/",1,["get","n"]],["acos",["cos",["/",["get","n"],["get","n"]]]]],{},"",{}],
            "spec":{"type":"formatted","default":"","property-type":"data-driven",
                "expression":{"interpolated":false,"parameters":["zoom","feature","feature-state"]}},
            "cases":[{"feature":{"properties":{"n":-2.5}}}]
        });
        let result = |end: f64| {
            let mut fixed = input.clone();
            fixed["expression"][1][3] = json!(end);
            wire::evaluate(&fixed).unwrap()["results"][0].take()
        };
        let left = result(1_f64.next_down());
        let right = result(1.);
        assert_eq!(left["ok"]["sections"][0]["text"], "");
        assert_eq!(right["ok"]["sections"][0]["text"], " ");
        let report = json!({"input":input, "rust":left, "js":right});
        assert!(slice_angle_rounding(&report, 0, engine(1_f64.next_down()), engine(1.)).unwrap());
    }

    #[test]
    fn slice_rounding_requires_adjacent_exponents_and_both_replays() {
        let input = json!({"expression":["slice","0",-1,["^",["/",-1,0],["acos",["cos",-1]]]],"cases":[{}]});
        let mut report = json!({"input":input,"rust":{"ok":{"t":"str","v":"0"}},"js":{"ok":{"t":"str","v":""}}});
        assert!(slice_angle_rounding(&report, 0, engine(1_f64.next_down()), engine(1.)).unwrap());
        assert!(!slice_angle_rounding(&report, 0, engine(1_f64.next_down()), engine(1_f64.next_down())).unwrap());
        assert!(!slice_angle_rounding(&report, 0, engine(1_f64.next_down()), engine(1_f64.next_up())).unwrap());
        let mut reversed = report.clone();
        reversed["rust"] = report["js"].clone();
        reversed["js"] = report["rust"].clone();
        assert!(slice_angle_rounding(&reversed, 0, engine(1.), engine(1_f64.next_down())).unwrap());
        let mut array = json!({
            "input":{"expression":["slice",["literal",[1,2]],["acos",["cos",1]]],"cases":[{}]},
            "rust":{"ok":{"t":"array","v":[{"t":"num","v":1.0},{"t":"num","v":2.0}]}},
            "js":{"ok":{"t":"array","v":[{"t":"num","v":2}]}}
        });
        assert!(slice_angle_rounding(&array, 0, engine(1_f64.next_down()), engine(1.)).unwrap());
        array["js"]["ok"]["v"][0]["v"] = json!(2_f64.next_up());
        assert!(!slice_angle_rounding(&array, 0, engine(1_f64.next_down()), engine(1.)).unwrap());
        report["js"]["ok"]["v"] = json!("unrelated");
        assert!(!slice_angle_rounding(&report, 0, engine(1_f64.next_down()), engine(1.)).unwrap());
    }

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
