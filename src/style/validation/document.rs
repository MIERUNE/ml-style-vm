//! Offline validation of the document fields outside layer declarations.
use super::{J, PropertyRange, PropertyType, RULES, Report, Structure, UnknownProperty, violated_limit};
use alloc::borrow::ToOwned;
use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

fn kind(v: &J) -> &'static str {
    match v {
        J::Array(_) => "array",
        J::Object(_) => "object",
        J::String(_) => "string",
        J::Number(_) => "number",
        J::Bool(_) => "boolean",
        J::Null => "null",
    }
}

fn wrong(out: &mut Report, path: &str, expected: &str, v: &J) {
    out.error(Structure, path, format!("{expected} expected, {} found", kind(v)));
}

// A consumer can enable serde_json's arbitrary_precision feature, so a JSON
// number need not fit in the evaluator's double-precision representation.
pub(super) fn number(out: &mut Report, value: &J, path: impl FnOnce() -> String) -> Option<f64> {
    if let Some(n) = value.as_f64() {
        return Some(n);
    }
    if value.is_number() {
        out.error(PropertyRange, path(), crate::parse::NUMBER_RANGE);
    } else {
        wrong(out, &path(), "number", value);
    }
    None
}

pub(super) fn fields(out: &mut Report, object: &J, section: &str, path: &str) {
    if out.lint
        && let Some(known) = RULES["$known"][section].as_array()
    {
        for key in object.as_object().into_iter().flatten().map(|(k, _)| k) {
            if section == "$root" && key == "constants" {
                continue;
            }
            if !known.iter().any(|allowed| allowed.as_str() == Some(key.as_str())) {
                let loc = if path.is_empty() { key.clone() } else { format!("{path}.{key}") };
                out.warn(UnknownProperty, loc, format!("Unknown property {key:?}."));
            }
        }
    }
    let Some(rules) = RULES[section].as_object() else { return };
    for (name, v) in object.as_object().into_iter().flatten() {
        let Some(rule) = rules.get(name) else { continue };
        let key = || if path.is_empty() { name.clone() } else { format!("{path}.{name}") };
        let expected = rule["type"].as_str().unwrap();
        match expected {
            "enum" => {
                if !rule["values"].as_array().unwrap().contains(v) {
                    let names =
                        rule["values"].as_array().unwrap().iter().filter_map(J::as_str).collect::<Vec<_>>().join(", ");
                    out.error(Structure, key(), format!("expected one of [{names}], {v} found"));
                }
            }
            "promoteId" => match v {
                J::String(_) => {}
                J::Object(map) => {
                    for (layer, property) in map {
                        if !property.is_string() {
                            wrong(out, &format!("{}[{layer:?}]", key()), "string", property);
                        }
                    }
                }
                J::Array(_) => wrong(out, &key(), "string or object of strings", v),
                _ if out.lint => {
                    out.warn(PropertyType, key(), "Ignoring promoteId. Expected a string or a map of property names.")
                }
                _ => {}
            },
            _ if expected != kind(v) => wrong(out, &key(), expected, v),
            "array" => {
                let a = v.as_array().unwrap();
                if let Some(n) = rule["length"].as_u64()
                    && n as usize != a.len()
                {
                    out.error(Structure, key(), format!("array length {n} expected, length {} found", a.len()));
                    continue;
                }
                for (i, item) in a.iter().enumerate() {
                    number(out, item, || format!("{}[{i}]", key()));
                }
            }
            "number" => {
                if let Some(n) = number(out, v, key)
                    && let Some((bound, limit)) = violated_limit(rule, n)
                {
                    let relation = if bound == "minimum" { "less" } else { "greater" };
                    out.error(PropertyRange, key(), format!("{v} is {relation} than the {bound} value {limit}"));
                }
            }
            _ => {}
        }
    }
}

pub(super) fn root(out: &mut Report, style: &J) {
    fields(out, style, "$root", "");
    if crate::value::json_truthy(&style["constants"]) {
        out.error(Structure, "constants", "constants have been deprecated as of v8");
    }
    if let Some(state) = style.get("state")
        && let Err(errors) = crate::GlobalState::check_declarations(state, false)
    {
        if state.is_object() {
            for error in errors {
                out.error(Structure, format!("state{}", error.path), error.message);
            }
        } else {
            wrong(out, "state", "object", state);
        }
    }
    if out.lint
        && let Some(state) = style["state"].as_object()
    {
        for (name, declaration) in state {
            if !declaration.is_object() {
                out.warn(
                    PropertyType,
                    format!("state[{}]", J::String(name.clone())),
                    "Expected a state declaration object. Using null.",
                );
            }
        }
    }
    for name in ["transition", "font-faces"] {
        if let Some(v) = style.get(name)
            && !v.is_object()
        {
            wrong(out, name, "object", v);
        }
    }
    fields(out, &style["transition"], "transition", "transition");
    if let Some(url) = style["glyphs"].as_str() {
        for token in ["{fontstack}", "{range}"] {
            if !url.contains(token) {
                out.error(Structure, "glyphs", format!(r#""glyphs" url must include a "{token}" token"#));
            }
        }
    }
    if let Some(sprites) = style.get("sprite")
        && !sprites.is_string()
    {
        if let Some(items) = sprites.as_array() {
            let mut ids = BTreeSet::new();
            let mut urls = BTreeSet::new();
            for (i, item) in items.iter().enumerate() {
                if !item.is_object() {
                    wrong(out, &format!("sprite[{i}]"), "object", item);
                    continue;
                }
                for (key, set) in [("id", &mut ids), ("url", &mut urls)] {
                    match item[key].as_str() {
                        None if item.get(key).is_none() => {
                            out.error(Structure, format!("sprite[{i}]"), format!("missing required property {key:?}"))
                        }
                        None => wrong(out, &format!("sprite[{i}].{key}"), "string", &item[key]),
                        Some(s) if !s.is_empty() && !set.insert(s) => {
                            let field = if key == "url" { "URLs" } else { "ids" };
                            out.error(
                                Structure,
                                "sprite",
                                format!("all the sprites' {field} must be unique, but {s} is duplicated"),
                            );
                        }
                        _ => {}
                    }
                }
            }
        } else {
            wrong(out, "sprite", "string", sprites);
        }
    }
    for (name, faces) in style["font-faces"].as_object().into_iter().flatten() {
        if faces.is_string() {
            continue;
        }
        let path = format!("font-faces.{name}");
        let Some(list) = faces.as_array() else {
            wrong(out, &path, "string or array", faces);
            continue;
        };
        for (i, face) in list.iter().enumerate() {
            let path = format!("{path}[{i}]");
            if !face.is_object() {
                wrong(out, &path, "object", face);
                continue;
            }
            if !face["url"].is_string() {
                wrong(out, &format!("{path}.url"), "string", &face["url"]);
            }
            let Some(ranges) = face.get("unicode-range") else { continue };
            let Some(items) = ranges.as_array() else {
                wrong(out, &format!("{path}.unicode-range"), "array", ranges);
                continue;
            };
            for (j, item) in items.iter().enumerate() {
                let key = || format!("{path}.unicode-range[{j}]");
                match item.as_str() {
                    None => wrong(out, &key(), "string", item),
                    Some(range) => {
                        if let Err(message) = unicode_range(range) {
                            out.error(Structure, key(), message);
                        }
                    }
                }
            }
        }
    }
}

fn unicode_range(s: &str) -> Result<(), String> {
    const INVALID: &str = r#"invalid unicode range, expected a value such as "U+26", "U+0-10FFFF" or "U+4??""#;
    fn point(s: &str) -> Result<u32, &'static str> {
        if !(1..=6).contains(&s.len()) || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(INVALID);
        }
        let n = u32::from_str_radix(s, 16).map_err(|_| INVALID)?;
        if n > 0x10ffff {
            return Err("unicode range is out of bounds, the maximum code point is U+10FFFF");
        }
        Ok(n)
    }
    let body = s.strip_prefix("U+").or_else(|| s.strip_prefix("u+")).ok_or(INVALID)?;
    if body.ends_with('?') {
        return (body.len() <= 6 && body.trim_end_matches('?').bytes().all(|b| b.is_ascii_hexdigit()))
            .then_some(())
            .ok_or_else(|| INVALID.to_owned());
    }
    let (start, end) = body.split_once('-').unwrap_or((body, body));
    if point(start)? > point(end)? {
        return Err(format!("unicode range start must not be greater than its end, but {s} is"));
    }
    Ok(())
}
