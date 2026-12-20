//! The JSON view of a style value and the JSON text used by coercions.
//! Object order, number spelling and the shape of typed arrays are observable.

use super::{Color, FormattedSection, ResolvedImage, Value, js_number_to_string};
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::{Value as Json, json};

/// Test raw style options and legacy defaults without constructing a typed value.
pub(crate) fn json_truthy(v: &Json) -> bool {
    match v {
        Json::Null => false,
        Json::Bool(b) => *b,
        Json::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Json::String(s) => !s.is_empty(),
        _ => true,
    }
}

fn color_json(color: &Color) -> Json {
    let [r, g, b, a] = color.premultiplied_rgba();
    json!({"r": r, "g": g, "b": b, "a": a})
}

fn image_json(image: &ResolvedImage) -> Json {
    json!({"name": image.name, "available": image.available})
}

fn section_json(section: &FormattedSection) -> Json {
    json!({
        "text": section.text,
        "image": section.image.as_deref().map(image_json),
        "scale": section.scale,
        "fontStack": section.font_stack,
        "textColor": section.text_color.as_ref().map(color_json),
        "verticalAlign": section.vertical_align,
    })
}

impl Value {
    /// Convert untyped JSON. Strings and arrays acquire style-specific types
    /// such as colors or padding only when the property requires them.
    pub fn from_json(input: &Json) -> Self {
        match input {
            Json::Null => Self::Null,
            Json::Bool(value) => Self::Bool(*value),
            Json::Number(number) => Self::Number(number.as_f64().unwrap_or(f64::NAN)),
            Json::String(text) => Self::from(text.as_str()),
            Json::Array(items) => Self::Array(items.iter().map(Self::from_json).collect()),
            Json::Object(entries) => {
                let properties = entries.iter().map(|(key, value)| (key.as_str().into(), Self::from_json(value)));
                Self::Object(Arc::new(properties.collect()))
            }
        }
    }

    /// Match the fields exposed by the JavaScript style evaluator.
    /// Non-finite numbers become JSON null, including inside typed values.
    pub fn to_json(&self) -> Json {
        let payload = self.json_payload();
        if self.has_values_wrapper() {
            Json::Object([("values".into(), payload)].into_iter().collect())
        } else {
            payload
        }
    }

    pub(super) fn has_values_wrapper(&self) -> bool {
        matches!(
            self,
            Self::Padding(_) | Self::NumberArray(_) | Self::ColorArray(_) | Self::VariableAnchorOffsetCollection(_)
        )
    }

    // The style operator stringifies a typed array without its "values"
    // wrapper. Nested items still use their complete JSON representation.
    pub(super) fn json_payload(&self) -> Json {
        match self {
            Self::Null => Json::Null,
            Self::Bool(value) => Json::Bool(*value),
            Self::Number(number) => Json::from(*number),
            Self::String(text) => Json::String(text.to_string()),
            Self::Array(items) => Json::Array(items.iter().map(Self::to_json).collect()),
            Self::Object(entries) => {
                Json::Object(entries.iter().map(|(key, value)| (key.to_string(), value.to_json())).collect())
            }
            Self::Color(color) => color_json(color),
            Self::ResolvedImage(image) => image_json(image),
            Self::Collator(collator) => json!({
                "locale": collator.locale, "sensitivity": collator.sensitivity(), "collator": {}
            }),
            Self::Formatted(label) => {
                let sections = Json::Array(label.sections.iter().map(section_json).collect());
                Json::Object([("sections".into(), sections)].into_iter().collect())
            }
            Self::ProjectionDefinition(projection) => json!({
                "from": projection.from, "to": projection.to, "transition": projection.transition
            }),
            Self::Padding(values) => Json::Array(values.iter().copied().map(Json::from).collect()),
            Self::NumberArray(values) => Json::Array(values.iter().copied().map(Json::from).collect()),
            Self::ColorArray(colors) => Json::Array(colors.iter().map(color_json).collect()),
            Self::VariableAnchorOffsetCollection(pairs) => Json::Array(pairs.iter().map(Self::to_json).collect()),
        }
    }
}

/// Write compact JSON with the number spelling used in style expressions.
/// All nested values share the same output buffer.
pub fn stringify(value: &Json) -> String {
    let mut output = Vec::new();
    write_json(&mut output, value);
    String::from_utf8(output).expect("JSON is UTF-8")
}

pub(crate) fn append_json(output: &mut Vec<u8>, value: &Json) {
    #[cfg(feature = "std")]
    serde_json::to_writer(output, value).expect("JSON value");
    #[cfg(not(feature = "std"))]
    output.extend_from_slice(&serde_json::to_vec(value).expect("JSON value"));
}

fn write_json(output: &mut Vec<u8>, value: &Json) {
    match value {
        Json::Number(number) => match number.as_f64() {
            Some(n) if n.is_finite() => output.extend_from_slice(js_number_to_string(n).as_bytes()),
            _ => output.extend_from_slice(b"null"),
        },
        Json::Array(items) => {
            output.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                write_json(output, item);
            }
            output.push(b']');
        }
        Json::Object(entries) => {
            output.push(b'{');
            for (index, (key, item)) in entries.iter().enumerate() {
                if index != 0 {
                    output.push(b',');
                }
                #[cfg(feature = "std")]
                serde_json::to_writer(&mut *output, key).unwrap();
                #[cfg(not(feature = "std"))]
                output.extend_from_slice(&serde_json::to_vec(key).unwrap());
                output.push(b':');
                write_json(output, item);
            }
            output.push(b'}');
        }
        Json::Null | Json::Bool(_) | Json::String(_) => append_json(output, value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Formatted;

    #[test]
    fn typed_arrays_keep_their_wrapper_only_in_json() {
        for (value, text) in [
            (Value::padding([1., 2., 3., 4.]), "[1,2,3,4]"),
            (Value::NumberArray(Arc::from(vec![-0., f64::NAN, f64::INFINITY])), "[0,null,null]"),
            (Value::ColorArray(Arc::from(vec![Color::BLACK])), r#"[{"r":0,"g":0,"b":0,"a":1}]"#),
            (
                Value::VariableAnchorOffsetCollection(Arc::from(vec![
                    Value::from("top"),
                    Value::from_json(&json!([0, 2])),
                ])),
                r#"["top",[0,2]]"#,
            ),
        ] {
            assert_eq!(value.to_js_string(), text);
            assert_eq!(value.json_text(), format!(r#"{{"values":{text}}}"#));
            let nested = Value::Array(Arc::from(vec![value]));
            assert_eq!(nested.to_js_string(), format!(r#"[{{"values":{text}}}]"#));
        }
    }

    #[test]
    fn object_text_preserves_order_and_escapes_nested_strings() {
        let input = json!({"z\"": [true, null, "駅\n", {"x": 1e-7}], "a": -0.0});
        let value = Value::from_json(&input);
        assert_eq!(value.to_js_string(), r#"{"z\"":[true,null,"駅\n",{"x":1e-7}],"a":0}"#);
        assert!(value.strict_eq(&value.clone()));
        assert!(!value.strict_eq(&Value::from_json(&input)));
    }

    #[test]
    fn formatted_text_omits_image_metadata() {
        let label = Formatted {
            sections: vec![FormattedSection {
                image: Some(Arc::new(ResolvedImage { name: "station".into(), available: true })),
                ..Default::default()
            }],
        };
        assert!(!label.is_empty());
        let value = Value::Formatted(Arc::new(label));
        assert_eq!(value.to_js_string(), "");
        assert_eq!(
            value.to_json()["sections"][0],
            json!({
                "text": "", "image": {"name": "station", "available": true},
                "scale": null, "fontStack": null, "textColor": null, "verticalAlign": null,
            })
        );
    }
}
