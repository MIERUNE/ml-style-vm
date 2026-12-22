//! A layer filter can use expression syntax or the older property-name
//! syntax. Determine the syntax for the whole tree before lowering any node.

use crate::{Expression, GlobalState, Object, ParseError, create_filter_with_state};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::{cmp::Ordering, mem::discriminant};
use serde_json::Value as Json;

/// Compile a layer's `filter` from JSON text using the MapLibre Style Spec's `isExpressionFilter`
/// rules, with a stack-safe nesting check (at most 127 nested containers) before invoking `serde_json`.
///
/// Pass a [`GlobalState`] to bind a snapshot or `None` to read the evaluation context.
pub fn compile_filter_str(json: &str, global_state: Option<&GlobalState>) -> Result<Expression, crate::ParseErrors> {
    let input = crate::compile::parse_json_str(json, crate::compile::MAX_JSON_TEXT_DEPTH).map_err(|message| {
        crate::ParseErrors::from(vec![ParseError { path: alloc::string::String::new(), message }])
    })?;
    compile_filter(&input, global_state)
}

/// Compile a layer's `filter` using the MapLibre Style Spec's `isExpressionFilter` rules.
/// The entire filter is interpreted as either legacy property comparisons
/// or an expression. Use [crate::compile_filter_expression] to force expression
/// syntax when a string literal could be read as an attribute name.
///
/// Pass a [`GlobalState`] to bind a snapshot or `None` to read the evaluation context.
pub fn compile_filter(filter: &Json, global_state: Option<&GlobalState>) -> Result<Expression, crate::ParseErrors> {
    compile_filter_with_state(filter, global_state.map(|s| s.0.clone())).map_err(Into::into)
}

pub(crate) fn compile_filter_with_state(
    filter: &Json,
    global_state: Option<Arc<Object>>,
) -> Result<Expression, Vec<ParseError>> {
    // Syntax detection and legacy lowering both walk nested filter groups.
    crate::check_expression_depth(filter)?;
    match syntax(filter) {
        Syntax::Legacy => create_filter_with_state(&lower_legacy(filter), global_state),
        Syntax::Expression | Syntax::Either => create_filter_with_state(filter, global_state),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Syntax {
    Expression,
    Legacy,
    /// Booleans and single-key `has` tests can occur in either syntax.
    Either,
}

fn split_filter(input: &Json) -> Option<(&str, &[Json])> {
    let (operator, arguments) = input.as_array()?.split_first()?;
    Some((operator.as_str().unwrap_or_default(), arguments))
}

pub(crate) fn is_legacy(input: &Json) -> bool {
    syntax(input) == Syntax::Legacy
}

fn syntax(input: &Json) -> Syntax {
    if input.is_boolean() {
        return Syntax::Either;
    }
    let Some((operator, arguments)) = split_filter(input) else { return Syntax::Legacy };
    match (operator, arguments) {
        ("has", []) => Syntax::Legacy,
        ("has", [key, ..]) if matches!(key.as_str(), Some("$id" | "$type")) => Syntax::Legacy,
        ("has", [_]) => Syntax::Either,
        ("in", [needle, first, ..]) if !needle.is_string() || first.is_array() => Syntax::Expression,
        ("in" | "!in" | "!has" | "none", _) => Syntax::Legacy,
        ("==" | "!=" | ">" | ">=" | "<" | "<=", [left, right]) if !left.is_array() && !right.is_array() => {
            Syntax::Legacy
        }
        ("any" | "all", children) => group_syntax(children),
        _ => Syntax::Expression,
    }
}

fn group_syntax(children: &[Json]) -> Syntax {
    // An expression operand decides the whole group. Otherwise a legacy
    // operand determines how to interpret its ambiguous siblings.
    let mut result = Syntax::Either;
    for child in children {
        match syntax(child) {
            Syntax::Expression => return Syntax::Expression,
            Syntax::Legacy => result = Syntax::Legacy,
            Syntax::Either => {}
        }
    }
    result
}

fn lower_legacy(input: &Json) -> Json {
    let Some((operator, arguments)) = split_filter(input) else { return Json::Bool(true) };
    let Some((key, values)) = arguments.split_first() else { return Json::Bool(operator != "any") };

    match operator {
        "all" | "any" | "none" => {
            let mut group = Vec::with_capacity(arguments.len() + 1);
            group.push(if operator == "any" { "any" } else { "all" }.into());
            for child in arguments {
                let condition = lower_legacy(child);
                group.push(if operator == "none" { negate(condition) } else { condition });
            }
            Json::Array(group)
        }
        "==" | "<" | ">" | "<=" | ">=" => comparison(operator, key, values.first()),
        "!=" => negate(comparison("==", key, values.first())),
        "in" => membership(key, values),
        "!in" => negate(membership(key, values)),
        "has" => presence(key),
        "!has" => negate(presence(key)),
        _ => Json::Bool(true),
    }
}

fn negate(condition: Json) -> Json {
    Json::Array(vec!["!".into(), condition])
}

fn comparison(operator: &str, key: &Json, value: Option<&Json>) -> Json {
    let value = value.cloned().unwrap_or_default();
    match key.as_str() {
        Some("$type") => Json::Array(vec![format!("filter-type-{operator}").into(), value]),
        // `filter-id-<=` compares `typeof` first, and a missing ID reads as null, so
        // `null <= null` holds for features without an ID or with a null one.
        Some("$id") if value.is_null() && matches!(operator, "<=" | ">=") => negate(presence(key)),
        Some("$id") => Json::Array(vec![format!("filter-id-{operator}").into(), value]),
        // Legacy property reads return undefined for an absent key. An expression
        // get returns null instead. Keep the presence guard inside any negation,
        // so the VM, filter analysis and matchers all observe the same rule.
        _ if value.is_null() && matches!(operator, "==" | "<=" | ">=") => {
            let equal = Json::Array(vec!["filter-==".into(), key.clone(), value]);
            Json::Array(vec!["all".into(), presence(key), equal])
        }
        _ => Json::Array(vec![format!("filter-{operator}").into(), key.clone(), value]),
    }
}

fn presence(key: &Json) -> Json {
    match key.as_str() {
        Some("$type") => Json::Bool(true),
        Some("$id") => Json::Array(vec!["filter-has-id".into()]),
        _ => Json::Array(vec!["filter-has".into(), key.clone()]),
    }
}

fn membership(key: &Json, candidates: &[Json]) -> Json {
    const SMALL_LIST_LIMIT: usize = 200;
    let Some(first) = candidates.first() else { return Json::Bool(false) };
    let mut values = candidates.to_vec();
    let target = key.as_str();
    let operator = match target {
        Some("$type") => "filter-type-in",
        Some("$id") => "filter-id-in",
        _ if values.len() > SMALL_LIST_LIMIT && values.iter().all(|v| discriminant(v) == discriminant(first)) => {
            // The sorted label order is observable through filter_constraints.
            values.sort_by(compare_labels);
            "filter-in-large"
        }
        _ => "filter-in-small",
    };
    let list = Json::Array(vec!["literal".into(), Json::Array(values)]);
    if matches!(target, Some("$id" | "$type")) {
        Json::Array(vec![operator.into(), list])
    } else {
        let test = Json::Array(vec![operator.into(), key.clone(), list]);
        if candidates.iter().any(Json::is_null) { Json::Array(vec!["all".into(), presence(key), test]) } else { test }
    }
}

fn compare_labels(left: &Json, right: &Json) -> Ordering {
    match (left, right) {
        (Json::Number(a), Json::Number(b)) => a.as_f64().partial_cmp(&b.as_f64()).unwrap_or(Ordering::Equal),
        (Json::String(a), Json::String(b)) => a.cmp(b),
        _ => Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use crate::{EvalContext, Feature, Properties, Value, compile_filter};

    #[test]
    fn id_ordering_against_null_matches_missing_and_null_ids() {
        let ids = [None, Some(Value::Null), Some(Value::Number(1.)), Some(Value::from("a"))];
        for (filter, expected) in [
            (json!([">=", "$id", null]), [true, true, false, false]),
            (json!(["<=", "$id", null]), [true, true, false, false]),
            (json!([">", "$id", null]), [false; 4]),
            (json!(["<", "$id", null]), [false; 4]),
            (json!(["==", "$id", null]), [true, true, false, false]),
        ] {
            let compiled = compile_filter(&filter, None).unwrap();
            for (id, expected) in ids.iter().zip(expected) {
                let mut feature = Feature::new(Properties::Object(Default::default()));
                feature.id = id.clone();
                let actual = compiled.evaluate(&EvalContext::at_zoom(0.).with_feature(&feature));
                assert_eq!(actual.as_bool(), Some(expected), "{filter} with id {id:?}");
            }
        }
    }

    use super::*;
    use serde_json::json;

    #[test]
    fn syntax_matches_upstream_is_expression_filter() {
        let cases: Json = serde_json::from_str(include_str!("../tests/compatibility/filter-syntax.json")).unwrap();
        for (group, legacy) in [("expression", false), ("legacy", true)] {
            let inputs = cases[group].as_array().unwrap();
            assert!(!inputs.is_empty());
            for input in inputs {
                assert_eq!(is_legacy(input), legacy, "style-spec {}: {input}", cases["version"]);
            }
        }
    }

    #[test]
    fn group_syntax_considers_all_siblings() {
        let shared = json!(["has", "class"]);
        let legacy = json!(["==", "rank", 1]);
        let expression = json!(["==", ["get", "rank"], 1]);
        assert_eq!(syntax(&json!(["all", shared, true])), Syntax::Either);
        assert_eq!(syntax(&json!(["any", shared, legacy])), Syntax::Legacy);
        assert_eq!(syntax(&json!(["all", legacy, ["any", shared, expression]])), Syntax::Expression);
        assert_eq!(syntax(&json!(["all", expression, legacy])), Syntax::Expression);
    }

    #[test]
    fn none_negates_each_child_and_preserves_metadata_targets() {
        let filter = json!(["none", ["has", "$id"], ["in", "$type", "LineString"], ["==", "rank", 3]]);
        assert_eq!(
            lower_legacy(&filter),
            json!([
                "all",
                ["!", ["filter-has-id"]],
                ["!", ["filter-type-in", ["literal", ["LineString"]]]],
                ["!", ["filter-==", "rank", 3]]
            ])
        );
    }

    #[test]
    fn only_large_uniform_property_lists_are_sorted() {
        let mut values: Vec<_> = (0..=200).rev().map(Json::from).collect();
        let key = json!("rank");
        assert_eq!(membership(&key, &[]), false);
        let small = membership(&key, &values[..200]);
        assert_eq!(small[0], "filter-in-small");
        assert_eq!(small[2][1][0], 200);
        let large = membership(&key, &values);
        assert_eq!(large[0], "filter-in-large");
        assert_eq!(large[2][1][0], 0);
        let ids = membership(&json!("$id"), &values);
        assert_eq!(ids[0], "filter-id-in");
        assert_eq!(ids[1][1][0], 200);
        values.push(json!("other"));
        assert_eq!(membership(&key, &values)[0], "filter-in-small");
    }
}
