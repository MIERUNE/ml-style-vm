//! Validate legacy function declarations without changing permissive stop lookup.
use super::{DiagnosticCode::*, J, Report, literals};
use crate::math;
use crate::{Spec, convert::FunctionType};
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec::Vec;

fn output(out: &mut Report, spec: &Spec, rule: &J, value: &J, path: impl Fn() -> String) {
    literals::check_value(out, spec, value, &path);
    if matches!(spec.ty, "color" | "padding" | "numberArray" | "colorArray")
        && crate::decode_property_value(value, spec.ty).is_none()
    {
        out.error(PropertyType, path(), format!("Invalid {} value.", spec.ty));
    }
    literals::check_range(out, rule, value, path);
}

pub(super) fn check(out: &mut Report, spec: &Spec, rule: &J, v: &J, path: &str) {
    use FunctionType::*;
    // The compiler already reports invalid numbers and excessive nesting.
    if crate::parse::check_literal(v).is_err() {
        return;
    }
    for key in v.as_object().into_iter().flat_map(|object| object.keys()) {
        if !matches!(key.as_str(), "expression" | "stops" | "base" | "property" | "type" | "colorSpace" | "default") {
            out.error(Structure, format!("{path}[{key:?}]"), "Unknown function property.");
        }
    }
    let Some(kind) = FunctionType::parse(v, spec.interpolated) else { return };
    let source = v.get("property").is_some();
    if v.get("type").is_some_and(|ty| !ty.is_string()) {
        out.error(PropertyType, format!("{path}.type"), "Expected a function type.");
    }
    if source && !spec.data_driven {
        out.error(PropertyType, path, "This property cannot depend on feature data.");
    }
    if (source || matches!(kind, Identity | Categorical)) && !v["property"].is_string() {
        out.error(PropertyType, format!("{path}.property"), "Expected a feature property name.");
    }
    if let Some(default) = v.get("default") {
        output(out, spec, rule, default, || format!("{path}.default"));
    }
    // Style Spec JS validates these keys for every function type, identity included.
    if v.get("base").is_some_and(|b| b.as_f64().is_none_or(|n| n <= 0.)) {
        out.error(PropertyRange, format!("{path}.base"), "Expected a positive numeric base.");
    }
    if v.get("colorSpace").is_some_and(|s| !s.is_string() || !matches!(spec.ty, "color" | "colorArray")) {
        out.error(PropertyType, format!("{path}.colorSpace"), "Expected a color space for a color property.");
    }
    if kind == Identity {
        if v.get("stops").is_some() {
            out.error(Structure, format!("{path}.stops"), "Identity functions cannot have stops.");
        }
        return;
    }
    let Some(rows) = v["stops"].as_array().filter(|a| !a.is_empty()) else {
        out.error(Structure, format!("{path}.stops"), "Expected at least one function stop.");
        return;
    };
    let composite = rows[0][0].is_object();
    if composite && !source {
        out.error(PropertyType, format!("{path}.property"), "Composite functions require a feature property.");
    }
    if (composite || !source) && !spec.zoom {
        out.error(PropertyType, path, "This property cannot vary with zoom.");
    }
    if kind == Exponential && !spec.interpolated {
        out.error(PropertyType, path, "This property does not support exponential interpolation.");
    }
    let mut zoom = None;
    let mut previous = None;
    let mut categories = BTreeSet::new();
    let mut category_type = None;
    for (i, row) in rows.iter().enumerate() {
        let Some([input, value]) = row.as_array().map(Vec::as_slice) else {
            out.error(Structure, format!("{path}.stops[{i}]"), "Expected an input and an output for this stop.");
            continue;
        };
        output(out, spec, rule, value, || format!("{path}.stops[{i}][1]"));
        let label = if composite {
            if let Some(object) = input.as_object() {
                for key in object.keys() {
                    if !matches!(key.as_str(), "zoom" | "value") {
                        out.error(
                            Structure,
                            format!("{path}.stops[{i}][0][{key:?}]"),
                            "Unknown composite stop property.",
                        );
                    }
                }
            }
            let Some(z) = input["zoom"].as_f64() else {
                out.error(PropertyType, format!("{path}.stops[{i}][0].zoom"), "Expected a numeric zoom.");
                continue;
            };
            if super::descending_stop(zoom, z) {
                out.error(
                    PropertyRange,
                    format!("{path}.stops[{i}][0].zoom"),
                    "Zoom stops must be in ascending order.",
                );
            }
            if zoom != Some(z) {
                previous = None;
                categories.clear();
                zoom = Some(z);
            }
            &input["value"]
        } else {
            input
        };
        let key = || {
            let suffix = if composite { ".value" } else { "" };
            format!("{path}.stops[{i}][0]{suffix}")
        };
        if kind == Categorical {
            let ty = core::mem::discriminant(label);
            if !(label.is_boolean() || label.is_string() || label.as_f64().is_some_and(|n| math::fract(n) == 0.))
                || *category_type.get_or_insert(ty) != ty
            {
                out.error(PropertyType, key(), "Use a single type of string, integer or boolean labels.");
            } else {
                let name = label.as_f64().map_or_else(|| label.to_string(), |n| crate::hash::number_key(n).to_string());
                if !categories.insert(name) {
                    out.error(PropertyRange, key(), "Duplicate categorical stop.");
                }
            }
        } else if let Some(n) = label.as_f64() {
            // Legacy tables allow repeated numeric stops within a zoom group.
            if super::descending_stop(previous, n) {
                out.error(PropertyRange, key(), "Numeric stops must be in ascending order.");
            }
            previous = Some(n);
        } else {
            out.error(PropertyType, key(), "Expected a numeric stop.");
        }
    }
}
