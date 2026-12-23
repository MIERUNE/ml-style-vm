//! Compare tagged outcomes, then reduce only inputs that reproduce the same failure.
use super::wire;
use serde_json::{Value as J, json};
use std::{
    error::Error,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdout, Command, Stdio},
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub(super) type Numbers = fn(f64, f64, bool) -> bool;

pub struct Oracle {
    pub(super) numbers: Numbers,
    child: Child,
    output: BufReader<ChildStdout>,
}

impl Oracle {
    pub fn start(package: &Path) -> Result<Self> {
        let manifest: J = serde_json::from_slice(&std::fs::read(package.join("package.json"))?)?;
        let reference: J = serde_json::from_str(include_str!("../../reference/style-spec.json"))?;
        if manifest["name"] != "@maplibre/maplibre-gl-style-spec" || manifest["version"] != reference["version"] {
            return Err(format!("Expected @maplibre/maplibre-gl-style-spec {}", reference["version"]).into());
        }
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/expression_replay/oracle.mjs");
        let mut child =
            Command::new("node").arg(script).arg(package).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let output = BufReader::new(child.stdout.take().unwrap());
        Ok(Self { child, output, numbers: strict })
    }

    pub(super) fn query(&mut self, request: &J) -> Result<J> {
        let input = self.child.stdin.as_mut().expect("piped stdin");
        writeln!(input, "{request}")?;
        input.flush()?;
        let mut line = String::new();
        if self.output.read_line(&mut line)? == 0 {
            return Err("Style Spec process exited before sending a reply".into());
        }
        Ok(serde_json::from_str(&line)?)
    }

    pub fn check(&mut self, request: &J) -> Result<Comparison> {
        let assert_true = match request.get("assertTrue") {
            None => false,
            Some(J::Bool(value)) => *value,
            _ => return Err("Expected a boolean assertTrue flag".into()),
        };
        let rust = wire::evaluate(request)?;
        let js = self.query(request)?;
        if request.get("style").is_some() {
            return super::style::compare(request, &rust, &js, self.numbers);
        }
        let result = compare_with(&rust, &js, request["cases"].as_array().unwrap().len(), self.numbers)?;
        if !assert_true || matches!(result, Comparison::Difference(_)) {
            return Ok(result);
        }
        // Both engines can agree on a false predicate, or fail to evaluate it at all.
        if result == Comparison::BothRejected {
            return Ok(Comparison::Difference(Difference { kind: "property_error", case: None, rust, js }));
        }
        for (i, row) in rust["results"].as_array().unwrap().iter().enumerate() {
            let kind = match row["ok"]["v"].as_bool() {
                Some(true) => continue,
                Some(false) => "property",
                None => "property_error",
            };
            return Ok(Comparison::Difference(Difference {
                kind,
                case: Some(i),
                rust: row.clone(),
                js: js["results"][i].clone(),
            }));
        }
        Ok(Comparison::Match)
    }
}

impl Drop for Oracle {
    fn drop(&mut self) {
        // Child::wait closes stdin, allowing the Node readline loop to finish at EOF.
        let _ = self.child.wait();
    }
}

#[derive(Debug, PartialEq)]
pub enum Comparison {
    Match,
    BothRejected,
    Difference(Difference),
}

#[derive(Debug, PartialEq)]
pub struct Difference {
    pub kind: &'static str,
    pub case: Option<usize>,
    pub rust: J,
    pub js: J,
}

// Negative zero, infinities and NaNs have their own tags. Positive zero must match exactly.
pub(super) fn strict(x: f64, y: f64, color: bool) -> bool {
    x.to_bits() == y.to_bits()
        || (x != 0.
            && y != 0.
            && x.is_sign_negative() == y.is_sign_negative()
            && x.to_bits().abs_diff(y.to_bits()) <= if color { 64 } else { 4 })
}

pub(super) fn equivalent(a: &J, b: &J, color: bool, numbers: Numbers) -> bool {
    match (a, b) {
        (J::Number(x), J::Number(y)) => numbers(x.as_f64().unwrap(), y.as_f64().unwrap(), color),
        (J::Array(x), J::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(x, y)| equivalent(x, y, color, numbers))
        }
        (J::Object(x), J::Object(y)) => {
            let color = color || a["t"] == "color";
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| equivalent(v, w, color, numbers)))
        }
        _ => a == b,
    }
}

pub(super) fn unsupported(v: &J) -> bool {
    match v {
        J::Object(o) => v["t"] == "unsupported" || o.values().any(unsupported),
        J::Array(a) => a.iter().any(unsupported),
        _ => false,
    }
}

#[cfg(test)]
pub(super) fn compare(rust: &J, js: &J, count: usize) -> Result<Comparison> {
    compare_with(rust, js, count, strict)
}

fn compare_with(rust: &J, js: &J, count: usize, numbers: Numbers) -> Result<Comparison> {
    use Comparison::{BothRejected, Match};
    let failure =
        |kind, case, r: &J, j: &J| Comparison::Difference(Difference { kind, case, rust: r.clone(), js: j.clone() });
    match (rust["status"].as_str(), js["status"].as_str()) {
        (_, Some("parse_exception")) => return Ok(failure("parse_exception", None, rust, js)),
        (Some("parse_error"), Some("parse_error")) => return Ok(BothRejected),
        (Some("parse_error"), Some("ok")) | (Some("ok"), Some("parse_error")) => {
            return Ok(failure("parse", None, rust, js));
        }
        (Some("ok"), Some("ok")) => {}
        _ => return Err(format!("Invalid oracle response: {js}").into()),
    }
    let results = |v: &J| v["results"].as_array().map(Vec::len);
    if results(rust) != Some(count) || results(js) != Some(count) {
        return Err("Oracle result count differs from the input case count".into());
    }
    for i in 0..count {
        let (a, b) = (&rust["results"][i], &js["results"][i]);
        if unsupported(a) || unsupported(b) {
            return Err("Unsupported value in the expression protocol".into());
        }
        if b.get("exception").is_some() {
            return Ok(failure("exception", Some(i), a, b));
        }
        if a.get("runtime_error").is_some() && b.get("runtime_error").is_some() {
            continue;
        }
        match (a.get("ok"), b.get("ok")) {
            (Some(x), Some(y)) => {
                if !equivalent(x, y, false, numbers) {
                    return Ok(failure("value", Some(i), a, b));
                }
            }
            _ if a.get("runtime_error").is_some() || b.get("runtime_error").is_some() => {
                return Ok(failure("runtime", Some(i), a, b));
            }
            _ => return Err(format!("Malformed outcome: {a} vs {b}").into()),
        }
    }
    Ok(Match)
}

// Keep actual values or the error class and message. Paths and case indices move as we shrink.
fn signature(v: &J) -> J {
    if let Some(message) = v.get("runtime_error") {
        return json!({"runtime_error":message});
    }
    match v["status"].as_str() {
        Some("ok") => json!("compiled"),
        Some("parse_error") => json!({"parse_error":v["errors"][0]["message"]}),
        _ => v.clone(),
    }
}

impl Difference {
    fn same_failure(&self, other: &Self) -> bool {
        self.kind == other.kind
            && signature(&self.rust) == signature(&other.rust)
            && signature(&self.js) == signature(&other.js)
    }
}

// Try one change at a time. Never spend a large input's entire budget on a list of eager clones.
struct Reducer<F> {
    input: J,
    diff: Difference,
    attempts: usize,
    check: F,
}

const LIMIT: usize = 128;

impl<F: FnMut(&J) -> Result<Comparison>> Reducer<F> {
    fn accept(&mut self, candidate: J) -> Result<bool> {
        if self.attempts == LIMIT {
            return Ok(false);
        }
        self.attempts += 1;
        if let Comparison::Difference(next) = (self.check)(&candidate)?
            && self.diff.same_failure(&next)
        {
            self.diff = next;
            self.input = candidate;
            return Ok(true);
        }
        Ok(false)
    }

    // Remove whole context objects first, then individual keys that were not observed.
    fn fields(&mut self, path: &str) -> Result<()> {
        let Some(obj) = self.input.pointer(path).and_then(J::as_object) else { return Ok(()) };
        let keys = obj.keys().cloned().collect::<Vec<_>>();
        for key in keys {
            if self.attempts == LIMIT {
                break;
            }
            if path.is_empty() && key != "globalState" {
                continue;
            }
            let mut candidate = self.input.clone();
            candidate.pointer_mut(path).unwrap().as_object_mut().unwrap().shift_remove(&key);
            if !self.accept(candidate)? {
                let key = key.replace('~', "~0").replace('/', "~1");
                self.fields(&format!("{path}/{key}"))?;
            }
        }
        Ok(())
    }

    fn context(&mut self) -> Result<()> {
        self.fields("")?;
        for i in 0..self.input["cases"].as_array().unwrap().len() {
            if self.attempts == LIMIT {
                break;
            }
            self.fields(&format!("/cases/{i}"))?;
        }
        Ok(())
    }

    // Replace expressions with subexpressions. Keep the property specification fixed.
    fn project(&mut self, path: &str) -> Result<()> {
        if self.attempts == LIMIT {
            return Ok(());
        }
        let Some(args) = self.input.pointer(path).and_then(J::as_array) else { return Ok(()) };
        if args.first().is_some_and(|op| op == "literal") {
            return Ok(());
        }
        let len = args.len();
        for i in 1..len {
            if self.attempts == LIMIT {
                return Ok(());
            }
            let mut candidate = self.input.clone();
            *candidate.pointer_mut(path).unwrap() = self.input.pointer(path).unwrap()[i].clone();
            if self.accept(candidate)? {
                return self.project(path);
            }
        }
        for i in 1..len {
            if self.attempts == LIMIT {
                break;
            }
            self.project(&format!("{path}/{i}"))?;
        }
        Ok(())
    }
}

pub fn shrink(input: &J, diff: Difference, check: impl FnMut(&J) -> Result<Comparison>) -> Result<J> {
    let mut r = Reducer { input: input.clone(), diff, attempts: 0, check };
    let cases = input["cases"].as_array().unwrap();
    if cases.len() > 1 {
        let mut one = input.clone();
        one["cases"] = json!([cases[r.diff.case.unwrap_or(0)]]);
        r.accept(one)?;
    }
    r.context()?;
    // Projecting a predicate to a false subexpression would change the property being checked.
    if input.get("style").is_none() && input["assertTrue"] != true {
        r.project("/expression")?;
        if r.input["expression"] != input["expression"] {
            r.context()?;
        }
    }
    let d = r.diff;
    let mut report = json!({"input":r.input,"kind":d.kind,"case":d.case,"rust":d.rust,"js":d.js,"attempts":r.attempts});
    // Surface large ULP distances near zero alongside the actual difference in premultiplied color.
    if d.rust["ok"]["t"] == "color" && d.js["ok"]["t"] == "color" {
        let mut abs = 0.0_f64;
        let mut ulps = 0_u64;
        let mut same_rgba8 = true;
        let byte = |x: f64| (x.clamp(0.0, 1.0) * 255.).round() as u8;
        for channel in ["r", "g", "b", "a"] {
            let Some(a) = d.rust["ok"][channel]["v"].as_f64() else { return Ok(report) };
            let Some(b) = d.js["ok"][channel]["v"].as_f64() else { return Ok(report) };
            abs = abs.max((a - b).abs());
            ulps = ulps.max(a.to_bits().abs_diff(b.to_bits()));
            same_rgba8 &= byte(a) == byte(b);
        }
        report["premultiplied"] = json!({"max_abs":abs,"max_ulps":ulps,"same_rgba8":same_rgba8});
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numeric_tolerance_does_not_apply_to_strings() {
        let text = |s: &str| json!({"status":"ok","results":[{"ok":{"t":"str","v":s}}]});
        for (a, b) in [
            ("01", "1"),
            ("road-01", "road-1"),
            ("-0", "0"),
            ("1e3", "1000"),
            ("tan=1.557407724654902", "tan=1.5574077246549023"),
        ] {
            assert!(
                matches!(
                    compare(&text(a), &text(b), 1).unwrap(),
                    Comparison::Difference(Difference { kind: "value", .. })
                ),
                "{a:?} vs {b:?}"
            );
        }
        assert_eq!(compare(&text("01"), &text("01"), 1).unwrap(), Comparison::Match);
    }

    #[test]
    fn strict_numeric_bounds_and_distinct_outcomes() {
        let n = |ulps| json!({"t":"num","v":f64::from_bits(1.0_f64.to_bits()+ulps)});
        assert!(equivalent(&n(0), &n(4), false, strict));
        assert!(!equivalent(&n(0), &n(5), false, strict));
        assert!(equivalent(&n(0), &n(64), true, strict));
        assert!(!equivalent(&n(0), &n(65), true, strict));
        assert!(!equivalent(&json!({"t":"null"}), &json!({"t":"undefined"}), false, strict));
        assert!(!equivalent(&json!({"t":"-0"}), &json!({"t":"num","v":0}), false, strict));
        let a = json!({"status":"ok","results":[{"runtime_error":"invalid"}]});
        let b = json!({"status":"ok","results":[{"ok":{"t":"null"}}]});
        assert!(matches!(compare(&a, &b, 1).unwrap(), Comparison::Difference(Difference { kind: "runtime", .. })));
        assert!(compare(&a, &b, 2).is_err());
        assert!(compare(&a, &json!({"status":"input_error"}), 1).is_err());
        let rejected = json!({"status":"parse_error","errors":[]});
        assert_eq!(compare(&rejected, &rejected, 1).unwrap(), Comparison::BothRejected);
    }
}
