//! Values used by the evaluator. Text coercion and JSON serialization have
//! distinct representations for colors, formatted labels and typed arrays.

use alloc::string::String;
use alloc::string::ToString;
use alloc::vec::Vec;
mod json;
pub(crate) mod number;
mod object;
mod text;
pub(crate) use json::stringify as js_stringify;
pub(crate) use json::{append_json, json_truthy};
pub(crate) use number::{js_number_to_string, js_round, js_string_to_number};
pub use object::Object;

use super::color::Color;
use super::types::Type;
use alloc::sync::Arc;

/// Runtime result of evaluating a style expression.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Value {
    /// Missing or explicitly null value.
    Null,
    /// Boolean result.
    Bool(bool),
    /// Double-precision number.
    Number(f64),
    /// Shared UTF-8 text.
    String(Arc<str>),
    /// Style color.
    Color(Arc<Color>),
    /// Text comparison settings.
    Collator(Arc<super::intl::Collator>),
    /// Text and inline images with per-section styling.
    Formatted(Arc<Formatted>),
    /// Insets in top, right, bottom, left order.
    Padding(Arc<[f64; 4]>),
    /// Numeric property array.
    NumberArray(Arc<[f64]>),
    /// Color property array.
    ColorArray(Arc<[Color]>),
    /// Pairs of anchor names and corresponding horizontal and vertical offsets.
    VariableAnchorOffsetCollection(Arc<[Value]>),
    /// Image name and lookup result.
    ResolvedImage(Arc<ResolvedImage>),
    /// Transition between projections.
    ProjectionDefinition(Arc<ProjectionDefinition>),
    /// Array of expression values.
    Array(Arc<[Value]>),
    /// String-keyed dictionary.
    Object(Arc<Object>),
}

/// Image reference resolved against the current evaluation inputs.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedImage {
    /// Requested image name.
    pub name: String,
    /// Whether the image was registered at evaluation time.
    pub available: bool,
}

/// Blend between two named projections.
#[derive(Debug, Clone, PartialEq)]
pub struct ProjectionDefinition {
    /// Initial projection name.
    pub from: String,
    /// Target projection name.
    pub to: String,
    /// Weight of the target projection.
    pub transition: f64,
}

/// One run of text or an inline image in a formatted label.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
pub struct FormattedSection {
    /// Text for this run.
    pub text: String,
    /// Image for an inline image section.
    pub image: Option<Arc<ResolvedImage>>,
    /// Font size multiplier.
    pub scale: Option<f64>,
    /// Font family list for this run.
    pub font_stack: Option<String>,
    /// Override for the label color.
    pub text_color: Option<Color>,
    /// Vertical alignment for this run.
    pub vertical_align: Option<String>,
}

/// Rich label produced by a format expression.
#[derive(Debug, Clone)]
pub struct Formatted {
    /// Runs in display order.
    pub sections: Vec<FormattedSection>,
}

impl From<String> for Formatted {
    /// Create a single unstyled text section.
    fn from(text: String) -> Self {
        Self { sections: vec![FormattedSection { text, ..Default::default() }] }
    }
}

impl Formatted {
    /// Whether every section has empty text and no named image.
    pub fn is_empty(&self) -> bool {
        self.sections
            .iter()
            .all(|section| section.text.is_empty() && section.image.as_ref().is_none_or(|image| image.name.is_empty()))
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::String(Arc::from(text))
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::String(Arc::from(text))
    }
}

impl Value {
    pub(crate) fn copied_color(&self) -> Option<Color> {
        match self {
            Self::Color(c) => Some(**c),
            _ => None,
        }
    }

    pub(crate) fn color(color: Color) -> Self {
        Self::Color(Arc::new(color))
    }

    pub(crate) fn padding(sides: [f64; 4]) -> Self {
        Self::Padding(Arc::new(sides))
    }

    pub(crate) fn image(name: String, available: bool) -> Self {
        if name.is_empty() {
            return Self::Null;
        }
        Self::ResolvedImage(Arc::new(ResolvedImage { name, available }))
    }

    /// Read a number without coercion.
    pub fn as_f64(&self) -> Option<f64> {
        if let Value::Number(n) = self { Some(*n) } else { None }
    }

    /// Borrow string contents without coercion.
    pub fn as_str(&self) -> Option<&str> {
        if let Value::String(s) = self { Some(s) } else { None }
    }

    /// Whether the value is null.
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// Array types include the length. Mixed and empty arrays have item type `value`.
    pub fn type_of(&self) -> Type {
        match self {
            Value::Null => Type::Null,
            Value::Bool(_) => Type::Boolean,
            Value::Number(_) => Type::Number,
            Value::String(_) => Type::String,
            Value::Color(_) => Type::Color,
            Value::Collator(_) => Type::Collator,
            Value::Formatted(_) => Type::Formatted,
            Value::Padding(_) => Type::Padding,
            Value::NumberArray(_) => Type::NumberArray,
            Value::ColorArray(_) => Type::ColorArray,
            Value::VariableAnchorOffsetCollection(_) => Type::VariableAnchorOffsetCollection,
            Value::ResolvedImage(_) => Type::ResolvedImage,
            Value::ProjectionDefinition(_) => Type::ProjectionDefinition,
            Value::Object(_) => Type::Object,
            Value::Array(items) => {
                let mut types = items.iter().map(Value::type_of);
                let item = match types.next() {
                    Some(first) if types.all(|other| first.is_identical_to(&other)) => first,
                    _ => Type::Value,
                };
                Type::array(item, Some(items.len()))
            }
        }
    }

    /// Text produced by the style `to-string` operator. A formatted label
    /// contributes its text sections, while a resolved image contributes its name.
    pub fn to_js_string(&self) -> String {
        match self {
            Value::Null => String::new(),
            Value::String(s) => s.to_string(),
            Value::Number(n) => js_number_to_string(*n),
            Value::Bool(b) => b.to_string(),
            Value::Color(c) => c.to_css_string(),
            Value::Formatted(f) => f.sections.iter().map(|s| s.text.as_str()).collect(),
            Value::ResolvedImage(i) => i.name.clone(),
            _ => {
                let mut out = String::new();
                self.append_text(&mut out);
                out
            }
        }
    }

    /// Append labels directly when concatenating or resolving tokens.
    pub(crate) fn append_text(&self, out: &mut String) {
        self.try_append_text(out, usize::MAX).expect("unbounded string");
    }

    pub(crate) fn join_text(values: &[Self], separator: &str) -> String {
        Self::try_join_text(values, separator, usize::MAX).expect("unbounded string")
    }

    pub(crate) fn try_join_text(values: &[Self], separator: &str, limit: usize) -> Option<String> {
        let mut text = String::new();
        if let Some((first, rest)) = values.split_first() {
            first.try_append_text(&mut text, limit)?;
            for value in rest {
                if separator.len() > limit - text.len() {
                    return None;
                }
                text.push_str(separator);
                value.try_append_text(&mut text, limit)?;
            }
        }
        Some(text)
    }

    /// Empty arrays and objects are truthy. Zero, NaN and empty strings are false.
    pub fn is_truthy(&self) -> bool {
        match self {
            Value::Null => false,
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::String(s) => !s.is_empty(),
            _ => true,
        }
    }

    /// Compare primitive values and the identity of arrays and objects.
    /// Specialized style values such as colors have no strict equality here.
    pub fn strict_eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a == b,
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Array(a), Value::Array(b)) => Arc::ptr_eq(a, b),
            (Value::Object(a), Value::Object(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    /// Numeric coercion for `to-number`. NaN lets the caller try the next argument.
    pub fn to_js_number(&self) -> f64 {
        match self {
            Value::Null => 0.0,
            Value::Bool(b) => f64::from(*b),
            Value::Number(n) => *n,
            Value::String(s) => js_string_to_number(s),
            Value::Array(items) => {
                // Array.join inserts commas between elements. Only singleton
                // arrays can contain another array without adding a comma.
                let mut values = items.as_ref();
                while let [Value::Array(inner)] = values {
                    values = inner.as_ref();
                }
                match values {
                    [] | [Value::Null] => 0.0,
                    // String(-0) is "0". A string containing "-0" keeps its sign.
                    [Value::Number(n)] if *n == 0.0 => 0.0,
                    [Value::Number(n)] => *n,
                    [Value::String(s)] => js_string_to_number(s),
                    [Value::Bool(_) | Value::Object(_)] => f64::NAN,
                    [only] => js_string_to_number(&only.to_js_string()),
                    _ => f64::NAN,
                }
            }
            _ => f64::NAN,
        }
    }
}

#[cfg(feature = "archive")]
variants!(Value {
    0 => Null,
    1 => Bool(a),
    2 => Number(a),
    3 => String(a),
    4 => Color(a),
    5 => Collator(a),
    6 => Formatted(a),
    7 => Padding(a),
    8 => NumberArray(a),
    9 => ColorArray(a),
    10 => VariableAnchorOffsetCollection(a),
    11 => ResolvedImage(a),
    12 => ProjectionDefinition(a),
    13 => Array(a),
    14 => Object(a),
});

#[cfg(feature = "archive")]
record!(ResolvedImage { name, available });

#[cfg(feature = "archive")]
record!(ProjectionDefinition { from, to, transition });

#[cfg(feature = "archive")]
record!(FormattedSection { text, image, scale, font_stack, text_color, vertical_align });

#[cfg(feature = "archive")]
record!(Formatted { sections });

const _: () = {
    #[cfg(target_pointer_width = "64")]
    assert!(core::mem::size_of::<Value>() <= 24 && core::mem::size_of::<Option<Value>>() <= 24);
    #[cfg(target_pointer_width = "32")]
    assert!(core::mem::size_of::<Value>() <= 16 && core::mem::size_of::<Option<Value>>() <= 16);
};

#[cfg(test)]
mod size_tests {
    use super::Value;
    use core::mem::size_of;

    #[test]
    fn value_layout_stays_compact() {
        #[cfg(target_pointer_width = "64")]
        const MAX_VALUE_SIZE: usize = 24;
        #[cfg(target_pointer_width = "32")]
        const MAX_VALUE_SIZE: usize = 16;

        assert!(size_of::<Value>() <= MAX_VALUE_SIZE, "Value is {} bytes", size_of::<Value>());
        assert!(size_of::<Option<Value>>() <= MAX_VALUE_SIZE, "Option<Value> is {} bytes", size_of::<Option<Value>>());
    }
}
