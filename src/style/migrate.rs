//! Rewrite legacy declarations using public expression operators.
use super::{Diagnostic, DiagnosticCode, LayerRefs, Severity, inherited, token_ranges, validation::property_spec};
use crate::math;
use crate::{
    Spec,
    convert::{self, FunctionType},
};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
use serde_json::{Value as J, json};

/// Counts refer to declarations. A nested filter counts once.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MigrationReport {
    /// Legacy functions converted to expressions.
    pub converted_functions: usize,
    /// Legacy filters converted to expressions.
    pub converted_filters: usize,
    /// Token templates converted to expressions.
    pub converted_tokens: usize,
    /// Candidates left in their original form, with locations in the input.
    pub skipped: Vec<Diagnostic>,
}

impl MigrationReport {
    fn skip(&mut self, path: String, reason: &str) {
        self.skipped.push(Diagnostic {
            severity: Severity::Warning,
            code: DiagnosticCode::MigrationSkipped,
            path,
            message: reason.into(),
        });
    }
}

/// Migrate supported v8 layer functions, filters and symbol placeholders in place.
/// Existing expressions and unsupported candidates are left intact. Inspect
/// [MigrationReport::skipped] and run [super::validate] separately for document checks.
pub fn migrate(style: &mut J) -> MigrationReport {
    let mut report = MigrationReport::default();
    let Some(layers) = style.get_mut("layers").and_then(J::as_array_mut) else { return report };
    let refs = LayerRefs::new(layers);
    let types: Vec<_> =
        layers.iter().map(|l| inherited(l, refs.parent(l), "type").and_then(J::as_str).map(str::to_owned)).collect();
    drop(refs);
    for (i, (layer, ty)) in layers.iter_mut().zip(types).enumerate() {
        if let Some(filter) = layer.get_mut("filter") {
            if crate::check_expression_depth(filter).is_err() {
                report.skip(format!("layers[{i}].filter"), "Filter exceeds the expression nesting limit.");
            } else if crate::filter::is_legacy(filter) {
                match modern_filter(filter).filter(|v| {
                    crate::compile_filter(filter, None).is_ok() && crate::compile_filter_expression(v, None).is_ok()
                }) {
                    Some(new) => {
                        *filter = new;
                        report.converted_filters += 1;
                    }
                    None => report.skip(
                        format!("layers[{i}].filter"),
                        "Unsupported or invalid legacy filter. Check its operators and operand types.",
                    ),
                }
            }
        }
        for section in ["layout", "paint"] {
            let Some(props) = layer.get_mut(section).and_then(J::as_object_mut) else { continue };
            for (name, value) in props {
                let tokens = section == "layout" && matches!(name.as_str(), "text-field" | "icon-image");
                let function = value.is_object()
                    && (value.get("stops").is_some() || value.get("type").is_some() || value.get("property").is_some());
                if !function && !(tokens && value.as_str().is_some_and(|s| token_ranges(s).next().is_some())) {
                    continue;
                }
                let path = || format!("layers[{i}].{section}[{name:?}]");
                let Some(spec) = ty.as_deref().and_then(|t| property_spec(t, section, name)) else {
                    report.skip(path(), "Unknown layer type or property. Check the layer and its reference.");
                    continue;
                };
                let candidate = if function {
                    modern_function(value, spec, tokens)
                } else {
                    Ok(convert::convert_token_string(value.as_str().unwrap()))
                };
                match candidate {
                    Err(reason) => report.skip(path(), reason),
                    Ok(new) => match crate::compile_with_spec(&new, spec, None, true) {
                        Err(errors) => report.skip(
                            path(),
                            &format!(
                                "Generated expression failed type checking. {}",
                                errors.first().map_or("", |e| &e.message)
                            ),
                        ),
                        Ok(_) => {
                            *value = new;
                            if function { report.converted_functions += 1 } else { report.converted_tokens += 1 }
                        }
                    },
                }
            }
        }
    }
    report
}

fn modern_function(input: &J, spec: &Spec<'_>, tokens: bool) -> Result<J, &'static str> {
    use FunctionType::*;
    crate::check_expression_depth(input).map_err(|_| "Function exceeds the expression nesting limit.")?;
    if input
        .as_object()
        .unwrap()
        .keys()
        .any(|k| !matches!(k.as_str(), "type" | "property" | "base" | "stops" | "colorSpace" | "default"))
        || input.get("type").is_some_and(|v| !v.is_string())
        || input.get("property").is_some_and(|v| !v.is_string())
        || input.get("base").is_some_and(|v| v.as_f64().is_none_or(|n| n <= 0.))
        || input.get("colorSpace").is_some_and(|v| !v.is_string() || spec.ty != "color")
        || crate::function::LegacyFunction::compile(input, spec).is_none()
    {
        return Err("Invalid or unsupported function parameters.");
    }
    let source = input.get("property").is_some();
    let kind = FunctionType::parse(input, spec.interpolated).ok_or("Unknown function type.")?;
    if kind == Identity {
        if !source || input.get("stops").is_some() || !matches!(spec.ty, "number" | "boolean" | "string") {
            return Err("Identity conversion requires a scalar property with matching fallback semantics.");
        }
    } else {
        let rows = input["stops"].as_array().filter(|a| !a.is_empty()).ok_or("Expected a nonempty list of stops.")?;
        if kind == Categorical && !source {
            return Err("Categorical stops require a property.");
        }
        let mut previous = None;
        let mut labels = crate::hash::HashSet::default();
        for row in rows {
            if row.as_array().is_none_or(|r| r.len() != 2) {
                return Err("Expected a pair at each stop.");
            }
            let label = &row[0];
            if label.is_object() {
                return Err("Composite stops may change zoom interpolation. Check both curves manually.");
            }
            if kind == Categorical {
                if core::mem::discriminant(label) != core::mem::discriminant(&rows[0][0])
                    || !(label.is_boolean()
                        || label.is_string()
                        || label.as_f64().is_some_and(|n| math::fract(n) == 0. && n.abs() < 9007199254740992.))
                {
                    return Err("Expected categorical labels of one supported type.");
                }
                if !labels.insert(label.as_f64().map_or_else(|| label.clone(), |n| J::from(n as i64))) {
                    return Err("Duplicate categorical label. Choose one output for each label.");
                }
            } else {
                let n = label.as_f64().ok_or("Expected numeric stops.")?;
                if previous.is_some_and(|p| p >= n) {
                    return Err("Duplicate or unordered stops. Use strictly increasing stop values.");
                }
                previous = Some(n);
            }
        }
    }
    // The direct evaluator returns the declaration default for missing or
    // mistyped inputs. Make that fallback explicit in the generated expression.
    let mut params = input.clone();
    if source && input.get("default").is_none() {
        params["default"] =
            spec.default_json().filter(|d| !d.is_null()).ok_or("No property default for missing inputs.")?.clone();
    }
    if params.get("default").into_iter().chain(params["stops"].as_array().into_iter().flatten().map(|r| &r[1])).any(
        |v| {
            v.is_null()
                || v.is_object()
                || crate::decode_property_value(v, spec.ty).is_none()
                || (spec.ty == "enum" && !v.as_str().is_some_and(|s| spec.enum_values().contains(s)))
        },
    ) {
        return Err("Invalid function output or default. Check the property type.");
    }
    let declaration = json!({"type":spec.ty,"tokens":tokens,"expression":{"interpolated":spec.interpolated}});
    convert::lower_function(&params, &declaration, convert::DuplicateStops::RejectConflicts)
        .map_err(|_| "Invalid legacy function. Check its stops and parameters.")
}

fn modern_filter(input: &J) -> Option<J> {
    let (op, args) = input.as_array()?.split_first()?;
    let op = op.as_str()?;
    if matches!(op, "all" | "any" | "none") {
        let mut group = vec![if op == "none" { "any" } else { op }.into()];
        for child in args {
            group.push(modern_filter(child)?);
        }
        let result = J::Array(group);
        return Some(if op == "none" { J::Array(vec!["!".into(), result]) } else { result });
    }
    let (key, values) = args.split_first()?;
    let get = match key.as_str()? {
        "$type" => json!(["geometry-type"]),
        "$id" => json!(["id"]),
        _ => json!(["get", key]),
    };
    if values.iter().any(|v| !v.is_string() && !v.is_boolean() && !v.is_number()) {
        return None;
    }
    let test = match (op, values) {
        ("has" | "!has", []) => match key.as_str()? {
            "$type" => J::Bool(true),
            "$id" => json!(["!=", get, null]),
            _ => json!(["has", key]),
        },
        ("==" | "!=", [v]) => json!([op, get, v]),
        ("<" | ">" | "<=" | ">=", [v]) => {
            let ty = if v.is_number() {
                "number"
            } else if v.is_string() {
                "string"
            } else {
                return None;
            };
            json!(["case", ["==", ["typeof", get], ty], [op, [ty, get], v], false])
        }
        ("in" | "!in", _) => {
            // Only compare scalar inputs. An array or object would make
            // expression 'in' fail even under negation or inside an 'any'.
            json!([
                "case",
                ["in", ["typeof", get], ["literal", ["string", "number", "boolean"]]],
                ["in", get, ["literal", values]],
                false
            ])
        }
        _ => return None,
    };
    Some(if matches!(op, "!in" | "!has") { json!(["!", test]) } else { test })
}
