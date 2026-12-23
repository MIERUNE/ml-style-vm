//! Values used by the evaluator. Text coercion and JSON serialization have
//! distinct representations for colors, formatted labels and typed arrays.

use alloc::string::String;
use alloc::string::ToString;
use alloc::vec::Vec;
mod equality;
mod json;
pub(crate) mod number;
mod object;
mod text;
pub(crate) use equality::StructuralEq;
pub(crate) use json::stringify as js_stringify;
pub(crate) use json::{append_json, json_truthy};
pub(crate) use number::{js_number_to_string, js_round, js_string_to_number};
pub use object::Object;
pub(crate) use object::ObjectKey;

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
#[non_exhaustive]
pub struct ResolvedImage {
    /// Requested image name.
    pub name: String,
    /// Whether the image was registered at evaluation time.
    pub available: bool,
}

/// Blend between two named projections.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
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
#[non_exhaustive]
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

impl ResolvedImage {
    /// Name an image and record whether it was available.
    pub fn new(name: impl Into<String>, available: bool) -> Self {
        Self { name: name.into(), available }
    }
}

impl ProjectionDefinition {
    /// Blend from one named projection to another with the target's weight.
    pub fn new(from: impl Into<String>, to: impl Into<String>, transition: f64) -> Self {
        Self { from: from.into(), to: to.into(), transition }
    }
}

impl Formatted {
    // Share the allocation path across the label compiler, functions and tree coercions.
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(crate) fn plain(text: String) -> Arc<Self> {
        Arc::new(Self::from(text))
    }

    /// Create a label from sections in display order.
    pub fn new(sections: Vec<FormattedSection>) -> Self {
        Self { sections }
    }

    /// Whether every section has empty text and no named image.
    pub fn is_empty(&self) -> bool {
        self.sections
            .iter()
            .all(|section| section.text.is_empty() && section.image.as_ref().is_none_or(|image| image.name.is_empty()))
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

impl From<f64> for Value {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

impl From<Color> for Value {
    fn from(color: Color) -> Self {
        Self::Color(Arc::new(color))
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

    /// Read a boolean without coercion.
    pub fn as_bool(&self) -> Option<bool> {
        if let Value::Bool(b) = self { Some(*b) } else { None }
    }

    /// Read a number without coercion.
    pub fn as_f64(&self) -> Option<f64> {
        if let Value::Number(n) = self { Some(*n) } else { None }
    }

    /// Borrow string contents without coercion.
    pub fn as_str(&self) -> Option<&str> {
        if let Value::String(s) = self { Some(s) } else { None }
    }

    /// Borrow a style color without coercion.
    pub fn as_color(&self) -> Option<&Color> {
        if let Value::Color(c) = self { Some(c) } else { None }
    }

    /// Borrow a formatted label without coercion.
    pub fn as_formatted(&self) -> Option<&Formatted> {
        if let Value::Formatted(f) = self { Some(f) } else { None }
    }

    /// Borrow a resolved image reference without coercion.
    pub fn as_resolved_image(&self) -> Option<&ResolvedImage> {
        if let Value::ResolvedImage(img) = self { Some(img) } else { None }
    }

    /// Read padding sides `[top, right, bottom, left]` without coercion.
    pub fn as_padding(&self) -> Option<[f64; 4]> {
        if let Value::Padding(p) = self { Some(**p) } else { None }
    }

    /// Borrow a numeric property array without coercion.
    pub fn as_number_array(&self) -> Option<&[f64]> {
        if let Value::NumberArray(a) = self { Some(a) } else { None }
    }

    /// Borrow a color property array without coercion.
    pub fn as_color_array(&self) -> Option<&[Color]> {
        if let Value::ColorArray(a) = self { Some(a) } else { None }
    }

    /// Borrow an expression array without coercion.
    pub fn as_array(&self) -> Option<&[Value]> {
        if let Value::Array(a) = self { Some(a) } else { None }
    }

    /// Borrow an object dictionary without coercion.
    pub fn as_object(&self) -> Option<&Object> {
        if let Value::Object(o) = self { Some(o) } else { None }
    }

    /// Borrow a projection transition definition without coercion.
    pub fn as_projection_definition(&self) -> Option<&ProjectionDefinition> {
        if let Value::ProjectionDefinition(p) = self { Some(p) } else { None }
    }

    /// Borrow a collator without coercion.
    pub fn as_collator(&self) -> Option<&super::intl::Collator> {
        if let Value::Collator(c) = self { Some(c) } else { None }
    }

    /// Borrow a variable anchor offset collection without coercion.
    pub fn as_variable_anchor_offset_collection(&self) -> Option<&[Value]> {
        if let Value::VariableAnchorOffsetCollection(items) = self { Some(items) } else { None }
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

    /// Compare a state input before reusing an expression result with all other inputs unchanged.
    ///
    /// Arrays and objects must share storage because expression equality observes their
    /// identity. Other values use [structural equality](Self::structural_eq), including
    /// the distinction between positive and negative zero.
    pub fn cache_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Array(a), Self::Array(b))
            | (Self::VariableAnchorOffsetCollection(a), Self::VariableAnchorOffsetCollection(b)) => Arc::ptr_eq(a, b),
            (Self::Object(a), Self::Object(b)) => Arc::ptr_eq(a, b),
            _ => self.leaf_eq(other),
        }
    }

    /// Deep structural equality. Use [cache_eq](Self::cache_eq) when deciding whether
    /// an expression can observe a change in a state input.
    ///
    /// Unlike [`Self::strict_eq`] (which follows JS `===` reference identity on arrays/objects
    /// and ignores style values), this compares every variant by value:
    /// numbers compare by IEEE-754 bit pattern (distinguishing `-0.0` from `+0.0` and treating
    /// identical `NaN` bit patterns as equal), arrays and objects compare element-wise
    /// (preserving object key order), and colors compare both premultiplied and unclipped
    /// interpolation channels. Nested containers are compared iteratively, visiting
    /// each pair of shared containers at most once.
    pub fn structural_eq(&self, other: &Value) -> bool {
        StructuralEq::default().values(self, other)
    }

    // Callers handle arrays of Values and objects according to their own identity rules.
    fn leaf_eq(&self, other: &Value) -> bool {
        fn opt_f64_eq(a: Option<f64>, b: Option<f64>) -> bool {
            a.map(f64::to_bits) == b.map(f64::to_bits)
        }
        fn opt_color_eq(a: Option<&Color>, b: Option<&Color>) -> bool {
            match (a, b) {
                (None, None) => true,
                (Some(x), Some(y)) => x.structural_eq(y),
                _ => false,
            }
        }
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Number(a), Value::Number(b)) => a.to_bits() == b.to_bits(),
            (Value::String(a), Value::String(b)) => a == b,
            (Value::Color(a), Value::Color(b)) => Arc::ptr_eq(a, b) || a.structural_eq(b),
            (Value::Collator(a), Value::Collator(b)) => Arc::ptr_eq(a, b) || a == b,
            (Value::Formatted(a), Value::Formatted(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.sections.len() == b.sections.len()
                        && a.sections.iter().zip(&b.sections).all(|(x, y)| {
                            x.text == y.text
                                && x.image == y.image
                                && opt_f64_eq(x.scale, y.scale)
                                && x.font_stack == y.font_stack
                                && opt_color_eq(x.text_color.as_ref(), y.text_color.as_ref())
                                && x.vertical_align == y.vertical_align
                        }))
            }
            (Value::Padding(a), Value::Padding(b)) => a.map(f64::to_bits) == b.map(f64::to_bits),
            (Value::NumberArray(a), Value::NumberArray(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.to_bits() == y.to_bits()))
            }
            (Value::ColorArray(a), Value::ColorArray(b)) => {
                Arc::ptr_eq(a, b) || (a.len() == b.len() && a.iter().zip(b.iter()).all(|(x, y)| x.structural_eq(y)))
            }
            (Value::ResolvedImage(a), Value::ResolvedImage(b)) => Arc::ptr_eq(a, b) || a == b,
            (Value::ProjectionDefinition(a), Value::ProjectionDefinition(b)) => {
                Arc::ptr_eq(a, b)
                    || (a.from == b.from && a.to == b.to && a.transition.to_bits() == b.transition.to_bits())
            }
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

    #[test]
    fn structural_colors_compare_channel_bits_including_interpolation_inputs() {
        use super::Formatted;
        use crate::color::Color;
        use alloc::sync::Arc;

        let values = |color| {
            let mut label = Formatted::from(alloc::string::String::from("abc"));
            label.sections[0].text_color = Some(color);
            [Value::from(color), Value::ColorArray(Arc::from([color])), Value::Formatted(Arc::new(label))]
        };
        let color = |bits| Color::premultiplied(f64::from_bits(bits), 0., 0., 1.);
        let bits = f64::NAN.to_bits();
        for ((a, b), c) in values(color(bits)).into_iter().zip(values(color(bits))).zip(values(color(bits ^ 1))) {
            assert!(a.structural_eq(&a.clone()));
            assert!(a.structural_eq(&b));
            assert!(!a.structural_eq(&c));
        }
        let wide = |r| Value::from(Color::new(r, 0., 0., 1.));
        assert!(wide(1.1).structural_eq(&wide(1.1)));
        assert!(!wide(1.1).structural_eq(&wide(1.2)));
    }

    #[test]
    fn typed_accessors_and_conversions_round_trip() {
        use super::{Formatted, Object, ProjectionDefinition, ResolvedImage};
        use crate::GlobalState;
        use crate::color::Color;
        use alloc::sync::Arc;

        assert_eq!(Value::from(true).as_bool(), Some(true));
        assert_eq!(Value::from(true).as_f64(), None);
        assert_eq!(Value::from(3.5).as_f64(), Some(3.5));
        assert_eq!(Value::from("hi").as_str(), Some("hi"));
        let red = Color::new(1.0, 0.0, 0.0, 1.0);
        assert_eq!(Value::from(red).as_color(), Some(&red));

        let fmt = Value::Formatted(Arc::new(Formatted::from(alloc::string::String::from("abc"))));
        assert_eq!(fmt.as_formatted().map(|f| f.sections[0].text.as_str()), Some("abc"));

        let img = Value::ResolvedImage(Arc::new(ResolvedImage { name: "pin".into(), available: true }));
        assert_eq!(img.as_resolved_image().map(|i| (i.name.as_str(), i.available)), Some(("pin", true)));

        let pad = Value::padding([1.0, 2.0, 3.0, 4.0]);
        assert_eq!(pad.as_padding(), Some([1.0, 2.0, 3.0, 4.0]));

        let nums = Value::NumberArray(Arc::from([1.0, 2.5]));
        assert_eq!(nums.as_number_array(), Some(&[1.0, 2.5][..]));

        let cols = Value::ColorArray(Arc::from([red]));
        assert_eq!(cols.as_color_array(), Some(&[red][..]));

        let arr = Value::Array(Arc::from([Value::from(1.0), Value::from("x")]));
        assert_eq!(arr.as_array().map(|a| a.len()), Some(2));

        let mut obj = Object::new();
        obj.insert("k".into(), Value::from(true));
        let obj_val = Value::Object(Arc::new(obj));
        assert_eq!(obj_val.as_object().and_then(|o| o.get("k")).and_then(Value::as_bool), Some(true));

        let proj = Value::ProjectionDefinition(Arc::new(ProjectionDefinition {
            from: "vertical-perspective".into(),
            to: "mercator".into(),
            transition: 0.5,
        }));
        assert_eq!(proj.as_projection_definition().map(|p| p.transition), Some(0.5));

        let collator = Value::Collator(Arc::new(crate::Collator::default()));
        assert!(collator.as_collator().is_some());

        let offsets = Value::VariableAnchorOffsetCollection(Arc::from([Value::from("top"), Value::from(0.0)]));
        assert_eq!(offsets.as_variable_anchor_offset_collection().map(|v| v.len()), Some(2));

        // Negative accessor checks on mismatched variants.
        assert!(Value::Null.as_bool().is_none());
        assert!(Value::Null.as_color().is_none());
        assert!(Value::Null.as_formatted().is_none());
        assert!(Value::Null.as_resolved_image().is_none());
        assert!(Value::Null.as_padding().is_none());
        assert!(Value::Null.as_number_array().is_none());
        assert!(Value::Null.as_color_array().is_none());
        assert!(Value::Null.as_array().is_none());
        assert!(Value::Null.as_object().is_none());
        assert!(Value::Null.as_projection_definition().is_none());
        assert!(Value::Null.as_collator().is_none());
        assert!(Value::Null.as_variable_anchor_offset_collection().is_none());

        // Structural equality across every variant, including mismatch and pointer-equality fast paths.
        assert!(Value::Null.structural_eq(&Value::Null));
        assert!(Value::from(true).structural_eq(&Value::from(true)));
        assert!(!Value::from(true).structural_eq(&Value::from(false)));
        assert!(Value::from("abc").structural_eq(&Value::from("abc")));
        assert!(!Value::from("abc").structural_eq(&Value::from("def")));
        assert!(!Value::from(1.0).structural_eq(&Value::Null));
        assert!(Value::from(0.0).structural_eq(&Value::from(0.0)));
        assert!(!Value::from(0.0).structural_eq(&Value::from(-0.0)));
        assert!(Value::from(f64::NAN).structural_eq(&Value::from(f64::NAN)));
        assert!(Value::from(red).structural_eq(&Value::from(red)));
        assert!(
            !Value::from(Color::new(1.0, 0.0, 0.0, 0.0)).structural_eq(&Value::from(Color::new(0.0, 1.0, 0.0, 0.0)))
        );

        let c1 = Value::Collator(Arc::new(crate::Collator {
            case_sensitive: true,
            diacritic_sensitive: false,
            locale: Some("en".into()),
        }));
        let c2 = Value::Collator(Arc::new(crate::Collator {
            case_sensitive: true,
            diacritic_sensitive: false,
            locale: Some("en".into()),
        }));
        let c3 = Value::Collator(Arc::new(crate::Collator {
            case_sensitive: false,
            diacritic_sensitive: false,
            locale: Some("en".into()),
        }));
        assert!(c1.structural_eq(&c2));
        assert!(!c1.structural_eq(&c3));

        let fmt_colored = Value::Formatted(Arc::new(Formatted {
            sections: alloc::vec![super::FormattedSection {
                text: "hi".into(),
                image: None,
                scale: Some(1.5),
                font_stack: Some("Sans".into()),
                text_color: Some(red),
                vertical_align: Some("center".into()),
            }],
        }));
        let fmt_colored_2 = Value::Formatted(Arc::new(Formatted {
            sections: alloc::vec![super::FormattedSection {
                text: "hi".into(),
                image: None,
                scale: Some(1.5),
                font_stack: Some("Sans".into()),
                text_color: Some(red),
                vertical_align: Some("center".into()),
            }],
        }));
        let fmt_no_color = Value::Formatted(Arc::new(Formatted {
            sections: alloc::vec![super::FormattedSection {
                text: "hi".into(),
                image: None,
                scale: Some(1.5),
                font_stack: Some("Sans".into()),
                text_color: None,
                vertical_align: Some("center".into()),
            }],
        }));
        assert!(fmt_colored.structural_eq(&fmt_colored_2));
        assert!(!fmt_colored.structural_eq(&fmt_no_color));
        assert!(!fmt_colored.structural_eq(&fmt));

        assert!(Value::padding([1.0, 2.0, 3.0, 4.0]).structural_eq(&Value::padding([1.0, 2.0, 3.0, 4.0])));
        assert!(!Value::padding([0.0, 0.0, 0.0, 0.0]).structural_eq(&Value::padding([-0.0, 0.0, 0.0, 0.0])));

        assert!(nums.structural_eq(&Value::NumberArray(Arc::from([1.0, 2.5]))));
        assert!(!nums.structural_eq(&Value::NumberArray(Arc::from([1.0, -0.0]))));
        assert!(cols.structural_eq(&Value::ColorArray(Arc::from([red]))));
        assert!(!cols.structural_eq(&Value::ColorArray(Arc::from([Color::BLACK]))));

        let va1 = Value::VariableAnchorOffsetCollection(Arc::from([Value::from("top"), Value::from(1.0)]));
        let va2 = Value::VariableAnchorOffsetCollection(Arc::from([Value::from("top"), Value::from(1.0)]));
        assert!(va1.structural_eq(&va2));

        assert!(
            img.structural_eq(&Value::ResolvedImage(Arc::new(ResolvedImage { name: "pin".into(), available: true })))
        );
        assert!(
            !img.structural_eq(&Value::ResolvedImage(Arc::new(ResolvedImage { name: "pin".into(), available: false })))
        );

        assert!(proj.structural_eq(&Value::ProjectionDefinition(Arc::new(ProjectionDefinition {
            from: "vertical-perspective".into(),
            to: "mercator".into(),
            transition: 0.5,
        }))));
        assert!(!proj.structural_eq(&Value::ProjectionDefinition(Arc::new(ProjectionDefinition {
            from: "vertical-perspective".into(),
            to: "mercator".into(),
            transition: 0.25,
        }))));

        let a1 = Value::Array(Arc::from([Value::from(1.0), Value::from(red)]));
        let a2 = Value::Array(Arc::from([Value::from(1.0), Value::from(red)]));
        assert!(!a1.strict_eq(&a2));
        assert!(a1.structural_eq(&a2));

        let mut o1 = Object::new();
        o1.insert("a".into(), Value::from(1.0));
        o1.insert("b".into(), Value::from(2.0));
        let mut o2 = Object::new();
        o2.insert("a".into(), Value::from(1.0));
        o2.insert("b".into(), Value::from(2.0));
        let mut o3 = Object::new();
        o3.insert("b".into(), Value::from(2.0));
        o3.insert("a".into(), Value::from(1.0));
        assert!(o1.structural_eq(&o2));
        assert!(!o1.structural_eq(&o3));
        assert!(Value::Object(Arc::new(o1)).structural_eq(&Value::Object(Arc::new(o2))));

        // GlobalState::structural_eq ignores null entries (same as absent keys) and key order.
        let g1 = GlobalState::from_values(&serde_json::json!({"a": 1, "b": "x"})).unwrap();
        let g2 = GlobalState::from_values(&serde_json::json!({"b": "x", "a": 1, "c": null})).unwrap();
        let g3 = GlobalState::from_values(&serde_json::json!({"a": 2, "b": "x"})).unwrap();
        assert!(g1.structural_eq(&g1.clone()));
        assert!(g1.structural_eq(&g2));
        assert!(!g1.structural_eq(&g3));
    }
}
