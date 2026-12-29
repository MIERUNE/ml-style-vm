//! Lower legacy style functions to expression JSON for the expression parser.
//! The style evaluator uses the same stop groups directly in `LegacyFunction`.

use crate::{hash::IndexMap, style::token_ranges};
use alloc::string::String;
use alloc::vec::Vec;
use serde_json::{Value as J, json};

pub fn is_function(input: &J) -> bool {
    input.is_object()
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum FunctionType {
    Identity,
    Categorical,
    Interval,
    Exponential,
}

impl FunctionType {
    pub(crate) fn parse(params: &J, interpolated: bool) -> Option<Self> {
        match params["type"].as_str() {
            Some("identity") => Some(Self::Identity),
            Some("categorical") => Some(Self::Categorical),
            Some("interval") => Some(Self::Interval),
            Some("exponential") => Some(Self::Exponential),
            Some(_) => None,
            None if interpolated => Some(Self::Exponential),
            None => Some(Self::Interval),
        }
    }
}

pub(crate) type Stop<'a> = (&'a J, &'a J);

pub(crate) fn stops(rows: &[J]) -> impl ExactSizeIterator<Item = Stop<'_>> + Clone {
    rows.iter().map(|row| (&row[0], &row[1]))
}

// Group labels using JS numeric equality while preserving the first JSON
// spelling in the converted expression. Other label types stay distinct.
#[derive(Clone, Copy, Eq)]
struct StopLabel<'a>(&'a J);

impl PartialEq for StopLabel<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self.0.as_f64(), other.0.as_f64()) {
            (Some(a), Some(b)) => a == b,
            _ => self.0 == other.0,
        }
    }
}

impl core::hash::Hash for StopLabel<'_> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        match self.0.as_f64() {
            Some(n) => state.write_u64(crate::hash::number_key(n)),
            None => crate::hash::hash_json(self.0, state),
        }
    }
}

// Preserve first-seen zoom order even for interleaved input. Conversion keeps the
// original JSON zoom labels, while runtime lookup uses numeric zooms.
pub(crate) fn by_zoom<'a, K: core::hash::Hash + Eq>(
    rows: &'a [J],
    key: impl Fn(&'a J) -> K,
) -> IndexMap<K, Vec<Stop<'a>>> {
    let mut groups = IndexMap::<K, Vec<_>>::default();
    for (input, output) in stops(rows) {
        groups.entry(key(&input["zoom"])).or_default().push((&input["value"], output));
    }
    groups
}

fn output_expression(value: &J) -> J {
    match value {
        J::Object(_) | J::Array(_) => J::Array(vec!["literal".into(), value.clone()]),
        _ => value.clone(),
    }
}

/// Convert a legacy function to type-checked expression JSON.
///
/// Like GL JS's `convertFunction`, composite functions use a linear zoom curve
/// for interpolated properties and a step curve otherwise. Inner curves use
/// base one. Conversion can therefore change values when `base` differs from one.
/// [`crate::style::migrate`] leaves composite functions unchanged.
///
/// Returns an error for malformed functions, conflicting duplicate stops or
/// generated expressions that fail type checking. Equivalent numeric labels
/// share one stop only when the outputs are identical.
pub fn convert_function(params: &J, spec: &J) -> Result<J, crate::ParseErrors> {
    let expression = lower_function(params, spec, DuplicateStops::RejectConflicts)?;
    // Callers that compile or migrate already type-check the generated expression.
    crate::compile_with_spec(&expression, &crate::Spec::from_json(spec), None, false)?;
    Ok(expression)
}

#[cold]
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn invalid(path: impl Into<String>, message: &str) -> Vec<crate::ParseError> {
    vec![crate::ParseError { path: path.into(), message: message.into() }]
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum DuplicateStops {
    RejectConflicts,
    MapLibre,
}

pub(crate) fn lower_function(params: &J, spec: &J, duplicates: DuplicateStops) -> Result<J, Vec<crate::ParseError>> {
    use FunctionType::*;
    crate::check_expression_depth(params)?;
    crate::parse::check_literal(params).map_err(|error| vec![error])?;
    crate::check_expression_depth(spec)?;
    crate::parse::check_literal(spec).map_err(|error| vec![error])?;
    let function = LegacyExpressionBuilder { params, spec };
    let interpolated = spec["expression"]["interpolated"] == true;
    let kind = FunctionType::parse(params, interpolated)
        .filter(|_| params.get("type").is_none_or(J::is_string))
        .ok_or_else(|| invalid("type", "Expected a supported legacy function type."))?;
    let source = params.get("property").is_some();
    if (source || matches!(kind, Identity | Categorical)) && !params["property"].is_string() {
        return Err(invalid("property", "Expected a feature property name."));
    }
    if kind == Identity {
        if params.get("stops").is_some() {
            return Err(invalid("stops", "Identity functions cannot have stops."));
        }
        return Ok(function.build_identity());
    }
    let rows = params["stops"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| invalid("stops", "Expected at least one function stop."))?;
    if params.get("base").is_some_and(|v| v.as_f64().is_none_or(|n| n <= 0.)) {
        return Err(invalid("base", "Expected a positive numeric base."));
    }
    if params.get("colorSpace").is_some_and(|v| !matches!(v.as_str(), Some("rgb" | "lab" | "hcl" | "oklab" | "oklch")))
    {
        return Err(invalid("colorSpace", "Unknown color space."));
    }
    let composite = rows[0][0].is_object();
    if composite && !source {
        return Err(invalid("property", "Composite functions require a feature property."));
    }
    let mut groups = IndexMap::<StopLabel, StopGroup>::default();
    let mut simple = StopGroup::default();
    for (i, row) in rows.iter().enumerate() {
        let Some([input, output]) = row.as_array().map(Vec::as_slice) else {
            return Err(invalid(format!("stops[{i}]"), "Expected a pair at each stop."));
        };
        let (group, label) = if composite {
            let zoom = &input["zoom"];
            if !zoom.is_number() {
                return Err(invalid(format!("stops[{i}][0].zoom"), "Expected a numeric zoom."));
            }
            (groups.entry(StopLabel(zoom)).or_default(), &input["value"])
        } else {
            (&mut simple, input)
        };
        group.insert(kind, duplicates, i, label, output)?;
    }
    if composite {
        // The outer curve follows the declaration. The inner curves use base one.
        let outer = if interpolated { Exponential } else { Interval };
        return Ok(function.build_curve(
            outer,
            json!(["zoom"]),
            1.0,
            groups.into_iter().map(|(StopLabel(zoom), group)| {
                (zoom, function.build_property_function(kind, group.rows.into_iter(), 1.0))
            }),
        ));
    }
    let base = params["base"].as_f64().unwrap_or(1.0);
    if source {
        return Ok(function.build_property_function(kind, simple.rows.into_iter(), base));
    }
    let tokens = spec["tokens"] == true;
    Ok(function.build_curve(
        kind,
        json!(["zoom"]),
        base,
        simple.rows.into_iter().map(|(zoom, output)| {
            let result = match output {
                J::String(text) if tokens => convert_token_string(text),
                _ => output_expression(output),
            };
            (zoom, result)
        }),
    ))
}

#[derive(Default)]
struct StopGroup<'a> {
    rows: Vec<Stop<'a>>,
    categories: crate::hash::HashMap<StopLabel<'a>, &'a J>,
}

impl<'a> StopGroup<'a> {
    fn insert(
        &mut self,
        kind: FunctionType,
        duplicates: DuplicateStops,
        index: usize,
        label: &'a J,
        output: &'a J,
    ) -> Result<(), Vec<crate::ParseError>> {
        let path = || format!("stops[{index}][0]");
        let previous = if kind == FunctionType::Categorical {
            if !matches!(label, J::String(_) | J::Number(_) | J::Bool(_))
                || self
                    .rows
                    .first()
                    .is_some_and(|(first, _)| core::mem::discriminant(*first) != core::mem::discriminant(label))
            {
                return Err(invalid(path(), "Expected categorical labels of one supported type."));
            }
            self.categories.insert(StopLabel(label), output)
        } else {
            let n = label.as_f64().ok_or_else(|| invalid(path(), "Expected a numeric stop."))?;
            if let Some(&(last, _)) = self.rows.last()
                && last.as_f64().is_some_and(|v| v > n)
            {
                return Err(invalid(path(), "Numeric stops must be in ascending order."));
            }
            self.rows.last().filter(|(last, _)| StopLabel(last) == StopLabel(label)).map(|&(_, v)| v)
        };
        if let Some(old) = previous {
            // A repeated stop can select different outputs at and just beyond
            // the threshold. Removing either output would change the curve.
            // In GL JS the first interval output is the step default,
            // so the second row supplies the first explicit threshold.
            if duplicates == DuplicateStops::MapLibre && kind == FunctionType::Interval && self.rows.len() == 1 {
                self.rows.push((label, output));
            } else if duplicates == DuplicateStops::RejectConflicts
                && crate::style::Syntax(old) != crate::style::Syntax(output)
            {
                return Err(invalid(
                    path(),
                    "Duplicate stop has a different output. Use distinct labels or evaluate the original function with Style::parse.",
                ));
            }
        } else {
            self.rows.push((label, output));
        }
        Ok(())
    }
}

struct LegacyExpressionBuilder<'a> {
    params: &'a J,
    spec: &'a J,
}

impl LegacyExpressionBuilder<'_> {
    fn property_lookup(&self) -> J {
        json!(["get", self.params["property"]])
    }

    fn build_identity(&self) -> J {
        let ty = self.spec["type"].as_str().unwrap_or_default();
        let lookup = self.property_lookup();
        let Some(default) = self.params.get("default") else {
            return if ty == "string" { J::Array(vec!["string".into(), lookup]) } else { lookup };
        };
        let args = match ty {
            "enum" => {
                let labels = match &self.spec["values"] {
                    J::Object(values) => values.keys().cloned().map(J::String).collect(),
                    J::Array(values) => values.clone(),
                    _ => Vec::new(),
                };
                vec!["match".into(), lookup, J::Array(labels), self.property_lookup(), default.clone()]
            }
            "array" => {
                vec![
                    "array".into(),
                    self.spec["value"].clone(),
                    self.spec["length"].clone(),
                    lookup,
                    output_expression(default),
                ]
            }
            "color" => vec!["to-color".into(), lookup, output_expression(default)],
            _ => vec![ty.into(), lookup, output_expression(default)],
        };
        J::Array(args)
    }

    fn build_property_function<'a>(
        &self,
        kind: FunctionType,
        rows: impl ExactSizeIterator<Item = Stop<'a>>,
        base: f64,
    ) -> J {
        match kind {
            FunctionType::Identity => unreachable!("identity has no curve"),
            FunctionType::Categorical => {
                let mut rows = rows.peekable();
                let boolean = rows.peek().is_some_and(|(label, _)| label.is_boolean());
                let mut args = Vec::with_capacity(rows.len() * 2 + 3);
                if boolean {
                    args.push("case".into());
                    for (label, output) in rows {
                        args.push(J::Array(vec!["==".into(), self.property_lookup(), label.clone()]));
                        args.push(output_expression(output));
                    }
                } else {
                    args.extend(["match".into(), self.property_lookup()]);
                    for (label, output) in rows {
                        args.extend([label.clone(), output_expression(output)]);
                    }
                }
                args.push(match self.params.get("default").or_else(|| self.spec.get("default")) {
                    Some(value) => output_expression(value),
                    None if self.spec["type"] == "resolvedImage" => "".into(),
                    None => J::Null,
                });
                J::Array(args)
            }
            FunctionType::Interval | FunctionType::Exponential => {
                let input = J::Array(vec!["number".into(), self.property_lookup()]);
                let curve =
                    self.build_curve(kind, input, base, rows.map(|(label, output)| (label, output_expression(output))));
                match self.params.get("default") {
                    Some(default) => J::Array(vec![
                        "case".into(),
                        json!(["==", ["typeof", self.property_lookup()], "number"]),
                        curve,
                        output_expression(default),
                    ]),
                    None => curve,
                }
            }
        }
    }

    fn build_curve<'a>(
        &self,
        kind: FunctionType,
        input: J,
        base: f64,
        mut rows: impl ExactSizeIterator<Item = (&'a J, J)>,
    ) -> J {
        let mut args = Vec::with_capacity(3 + 2 * rows.len());
        if kind == FunctionType::Interval {
            args.extend(["step".into(), input]);
            // The first output is the default, with no corresponding label.
            if let Some((_, initial)) = rows.next() {
                if rows.len() == 0 {
                    // A valid step needs at least one threshold.
                    args.extend([initial.clone(), 0.into(), initial]);
                } else {
                    args.push(initial);
                }
            }
        } else {
            let op = match self.params["colorSpace"].as_str() {
                Some("hcl") => "interpolate-hcl",
                Some("lab") => "interpolate-lab",
                Some("oklch") => "interpolate-oklch",
                Some("oklab") => "interpolate-oklab",
                _ => "interpolate",
            };
            let method = if base == 1.0 { json!(["linear"]) } else { json!(["exponential", base]) };
            args.extend([op.into(), method, input]);
        }
        for (label, output) in rows {
            args.extend([label.clone(), output]);
        }
        J::Array(args)
    }
}

/// Compile the same token ranges used for layout substitution and property discovery.
pub fn convert_token_string(text: &str) -> J {
    let mut parts = Vec::new();
    let mut cursor = 0;
    for key in token_ranges(text) {
        let get = json!(["get", &text[key.clone()]]);
        if key.start == 1 && key.end + 1 == text.len() {
            return J::Array(vec!["to-string".into(), get]);
        }
        if parts.is_empty() {
            parts.push("concat".into());
        }
        if cursor < key.start - 1 {
            parts.push(text[cursor..key.start - 1].into());
        }
        parts.push(get);
        cursor = key.end + 1;
    }
    if parts.is_empty() {
        return text.into();
    }
    if cursor < text.len() {
        parts.push(text[cursor..].into());
    }
    J::Array(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert_eq!(convert_token_string("a {b} c"), json!(["concat", "a ", ["get", "b"], " c"]));
        assert_eq!(convert_token_string("{b}"), json!(["to-string", ["get", "b"]]));
        assert_eq!(convert_token_string("plain"), json!("plain"));
        assert_eq!(convert_token_string("{a}{b}"), json!(["concat", ["get", "a"], ["get", "b"]]));
    }
}

#[cfg(feature = "archive")]
variants!(FunctionType {
    0 => Identity,
    1 => Categorical,
    2 => Interval,
    3 => Exponential,
});
