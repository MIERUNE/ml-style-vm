//! Convert evaluated inputs to the type requested by a style expression.
//! Only the final rejected input contributes to a coercion diagnostic.

use super::{EvalResult, Expr, MAX_BUILT_STRING, TreeContext, built_too_long, runtime_error};
use crate::color::Color;
use crate::types::Type;
use crate::value::{Formatted, Value};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::sync::Arc;

impl Expr {
    pub(super) fn eval_coercion(&self, ctx: &TreeContext, args: &[Expr], key: &str) -> EvalResult {
        let mut last = Value::Null;
        for (i, arg) in args.iter().enumerate() {
            let input = arg.eval(ctx)?;
            let converted = match self.ty {
                Type::Color => match &input {
                    Value::Color(_) => return Ok(input),
                    Value::String(text) => Color::parse(text).map(Value::color),
                    Value::Array(items) => match rgba(items) {
                        Ok(color) => return Ok(color),
                        Err(reason) if i + 1 == args.len() => return Err(runtime_error(reason.message(items), key)),
                        Err(_) => continue,
                    },
                    _ => None,
                },
                Type::Number => {
                    let n = input.to_js_number();
                    (!n.is_nan()).then_some(Value::Number(n))
                }
                Type::Boolean => Some(Value::Bool(input.is_truthy())),
                Type::Padding => parse_padding(&input),
                Type::NumberArray | Type::ColorArray => match convert_array(&self.ty, &input) {
                    Ok(value) => return Ok(value),
                    Err(index) if i + 1 == args.len() && matches!(input, Value::Array(_)) => {
                        let expected = if self.ty == Type::NumberArray { "a number" } else { "a CSS color string" };
                        return Err(runtime_error(
                            format!("Expected {expected} at index {index} of the {} input.", self.ty.kind()),
                            key,
                        ));
                    }
                    Err(_) => None,
                },
                Type::VariableAnchorOffsetCollection => parse_variable_anchor_offset_collection(&input),
                Type::ProjectionDefinition => valid_projection(&input).then(|| input.clone()),
                Type::Formatted => Some(Value::Formatted(Arc::new(Formatted::from(input.to_js_string())))),
                Type::ResolvedImage => return Ok(Value::image(input.to_js_string(), false)),
                _ => {
                    // Returning an existing string does not build a new one.
                    if input.as_str().is_some() {
                        return Ok(input);
                    }
                    let mut text = String::new();
                    input
                        .try_append_text(&mut text, MAX_BUILT_STRING)
                        .ok_or_else(|| built_too_long("to-string", key))?;
                    return Ok(Value::from(text));
                }
            };
            if let Some(value) = converted {
                return Ok(value);
            }
            last = input;
        }
        Err(runtime_error(coercion_error(&self.ty, &last), key))
    }
}

#[cold]
fn coercion_error(target: &Type, input: &Value) -> String {
    if target == &Type::Number {
        return format!("Could not convert {} to number.", input.json_text());
    }
    let text = input.as_str().map_or_else(|| input.json_text(), str::to_owned);
    format!("Could not parse {} from value '{text}'", target.kind())
}

pub(crate) enum InvalidRgba {
    Length,
    Rgb,
    Alpha,
}

impl InvalidRgba {
    #[cold]
    pub(crate) fn message(self, channels: &[Value]) -> String {
        let (shown, reason) = match self {
            Self::Length => {
                let text =
                    super::js_stringify(&serde_json::Value::Array(channels.iter().map(Value::to_json).collect()));
                return format!(
                    "Invalid rgba value {text}: expected an array containing either three or four numeric values."
                );
            }
            Self::Rgb => {
                let count = if matches!(channels.get(3), Some(Value::Number(_))) { 4 } else { 3 };
                (&channels[..count], "'r', 'g', and 'b' must be between 0 and 255.")
            }
            Self::Alpha => (channels, "'a' must be between 0 and 1."),
        };
        let mut text = String::new();
        for (i, value) in shown.iter().enumerate() {
            if i > 0 {
                text.push_str(", ");
            }
            value.append_text(&mut text);
        }
        format!("Invalid rgba value [{text}]: {reason}")
    }
}

pub(crate) fn rgba(channels: &[Value]) -> Result<Value, InvalidRgba> {
    let [red, green, blue, alpha @ ..] = channels else { return Err(InvalidRgba::Length) };
    if alpha.len() > 1 {
        return Err(InvalidRgba::Length);
    }
    let rgb = |value: &Value| {
        let n = value.as_f64().filter(|v| (0.0..=255.0).contains(v)).ok_or(InvalidRgba::Rgb)?;
        Ok(n / 255.0)
    };
    let (r, g, b) = (rgb(red)?, rgb(green)?, rgb(blue)?);
    let a = match alpha.first() {
        None => 1.0,
        Some(value) => value.as_f64().filter(|n| (0.0..=1.0).contains(n)).ok_or(InvalidRgba::Alpha)?,
    };
    Ok(Value::color(Color::new(r, g, b, a)))
}

fn parse_padding(input: &Value) -> Option<Value> {
    let sides = match input {
        Value::Padding(_) => return Some(input.clone()),
        Value::Number(n) => [*n; 4],
        Value::Array(items) => match &**items {
            [all] => [all.as_f64()?; 4],
            [y, x] => [y.as_f64()?, x.as_f64()?, y.as_f64()?, x.as_f64()?],
            [top, x, bottom] => [top.as_f64()?, x.as_f64()?, bottom.as_f64()?, x.as_f64()?],
            [top, right, bottom, left] => [top.as_f64()?, right.as_f64()?, bottom.as_f64()?, left.as_f64()?],
            _ => return None,
        },
        _ => return None,
    };
    Some(Value::padding(sides))
}

// Return the first rejected index without serializing the whole input in diagnostics.
fn convert_items<T>(input: &Value, parse: impl Fn(&Value) -> Option<T>) -> Result<Arc<[T]>, usize> {
    let items = match input {
        Value::Array(items) => &**items,
        scalar => core::slice::from_ref(scalar),
    };
    items.iter().enumerate().map(|(index, value)| parse(value).ok_or(index)).collect::<Result<Arc<[T]>, _>>()
}

fn convert_array(target: &Type, input: &Value) -> Result<Value, usize> {
    match (target, input) {
        (Type::NumberArray, Value::NumberArray(_)) | (Type::ColorArray, Value::ColorArray(_)) => Ok(input.clone()),
        (Type::NumberArray, _) => convert_items(input, Value::as_f64).map(Value::NumberArray),
        (Type::ColorArray, _) => convert_items(input, |item| Color::parse(item.as_str()?)).map(Value::ColorArray),
        _ => unreachable!("only number and color arrays use item coercion"),
    }
}

pub(crate) fn convert_property_array(ty: &str, input: &Value) -> Option<Value> {
    match ty {
        "padding" => parse_padding(input),
        "numberArray" => convert_array(&Type::NumberArray, input).ok(),
        "colorArray" => convert_array(&Type::ColorArray, input).ok(),
        "variableAnchorOffsetCollection" => parse_variable_anchor_offset_collection(input),
        _ => None,
    }
}

fn parse_variable_anchor_offset_collection(input: &Value) -> Option<Value> {
    let items = match input {
        Value::VariableAnchorOffsetCollection(_) => return Some(input.clone()),
        Value::Array(items) if !items.is_empty() => items,
        _ => return None,
    };
    const ANCHORS: [&str; 9] =
        ["center", "left", "right", "top", "bottom", "top-left", "top-right", "bottom-left", "bottom-right"];
    let (pairs, remainder) = items.as_chunks::<2>();
    let valid = remainder.is_empty()
        && pairs.iter().all(|[anchor, offset]| {
            anchor.as_str().is_some_and(|s| ANCHORS.contains(&s))
                && matches!(offset, Value::Array(xy) if matches!(&**xy, [Value::Number(_), Value::Number(_)]))
        });
    valid.then(|| Value::VariableAnchorOffsetCollection(items.clone()))
}

// Validation keeps the original representation, including a bare projection name.
pub(crate) fn valid_projection(input: &Value) -> bool {
    match input {
        Value::ProjectionDefinition(_) | Value::String(_) => true,
        Value::Array(items) => matches!(&**items, [Value::String(_), Value::String(_), Value::Number(_)]),
        Value::Object(fields) => matches!(
            (fields.get("from"), fields.get("to"), fields.get("transition")),
            (Some(Value::String(_)), Some(Value::String(_)), Some(Value::Number(_)))
        ),
        _ => false,
    }
}
