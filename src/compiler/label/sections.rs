//! Fixed-scale text runs. Keep each section, including empty strings, so the
//! renderer sees the same run boundaries and overrides as the tree evaluator.
use super::{CmpOp, Expr, Node, Type, Value, literal_string, property_key};
use crate::expr::FormatSection;
use crate::value::{Formatted, FormattedSection, ObjectKey};
use crate::{MAX_BOUND_BYTES, Properties};
use alloc::borrow::{Cow, ToOwned};

use alloc::sync::Arc;
use alloc::vec::Vec;

#[derive(Debug)]
pub(crate) struct Section {
    text: Text,
    scale: Option<f64>,
    color: Option<Arc<crate::color::Color>>,
}

#[derive(Debug)]
enum Text {
    Literal(Arc<str>),
    Field(ObjectKey),
    UnlessSameAsFirst(ObjectKey),
    Stringify(Arc<str>),
}

fn field(e: &Expr) -> Option<&Arc<str>> {
    let input = match &e.node {
        Node::Var { bound, .. } => bound.as_ref(),
        _ => e,
    };
    literal_string(property_key(input, "get")?)
}

// A string result in the first case arm can add a string assertion around
// coalesce. For strings and nulls the empty fallback always satisfies it.
fn field_or_empty(mut e: &Expr) -> Option<&Arc<str>> {
    if let Node::Assertion { args, .. } = &e.node
        && e.ty == Type::String
    {
        let [arg] = args.as_slice() else { return None };
        e = arg;
    }
    let Node::Coalesce(args) = &e.node else { return None };
    let [input, fallback] = args.as_slice() else { return None };
    if !literal_string(fallback)?.is_empty() {
        return None;
    }
    field(input)
}

fn compile_text(e: &Expr, first: Option<&Arc<str>>) -> Option<Text> {
    if let Some(s) = literal_string(e) {
        return Some(Text::Literal(s.clone()));
    }
    if let Node::Coercion { args, .. } = &e.node
        && e.ty == Type::String
        && let [input] = args.as_slice()
    {
        return super::property(input, "get").map(Text::Stringify);
    }
    if let Node::Case { branches, otherwise } = &e.node {
        let [(test, same)] = branches.as_slice() else { return None };
        let Node::Comparison { op: CmpOp::Eq, lhs, rhs, collator: None, .. } = &test.node else { return None };
        let key = field_or_empty(otherwise)?;
        if literal_string(same)?.is_empty() && field(lhs)? == first? && field(rhs)? == key {
            return Some(Text::UnlessSameAsFirst(ObjectKey::new(key.clone())));
        }
        return None;
    }
    field(e).or_else(|| field_or_empty(e)).cloned().map(ObjectKey::new).map(Text::Field)
}

pub(super) fn compile(parts: &[FormatSection]) -> Option<Vec<Section>> {
    let first = field(&parts.first()?.content);
    let mut sections = Vec::with_capacity(parts.len());
    for part in parts {
        if part.font.is_some() || part.vertical_align.is_some() {
            return None;
        }
        let scale = match &part.scale {
            None => None,
            Some(Expr { node: Node::Literal(Value::Number(n)), .. }) => Some(*n),
            _ => return None,
        };
        let color = match &part.text_color {
            None => None,
            Some(Expr { node: Node::Literal(Value::Color(c)), .. }) => Some(c.clone()),
            _ => return None,
        };
        sections.push(Section { text: compile_text(&part.content, first)?, scale, color });
    }
    Some(sections)
}

fn read<'a>(props: &'a Properties, key: &ObjectKey) -> Option<&'a str> {
    let s = props.string_or_empty(key)?;
    // At most one cached let binding. Defer to the tree for its
    // original size error and path if this field could exceed it.
    (s.len() <= MAX_BOUND_BYTES - size_of::<Value>()).then_some(s)
}

impl Section {
    fn text<'a>(&'a self, props: &'a Properties, first: Option<&str>) -> Option<Cow<'a, str>> {
        match &self.text {
            Text::Stringify(key) => {
                let value = props.get(key).unwrap_or(crate::PropertyRef::Null);
                Some(Cow::Owned(super::prop_to_string(value, true)?))
            }
            Text::Literal(s) => Some(Cow::Borrowed(s)),
            Text::Field(key) => read(props, key).map(Cow::Borrowed),
            Text::UnlessSameAsFirst(key) => {
                let s = read(props, key)?;
                // Null and "" compare differently, but either way the second
                // section is empty when both render as empty strings.
                Some(Cow::Borrowed(if s == first? { "" } else { s }))
            }
        }
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn evaluate(parts: &[Section], props: &Properties) -> Option<Arc<Formatted>> {
    let mut sections = Vec::<FormattedSection>::with_capacity(parts.len());
    for part in parts {
        let text = part.text(props, sections.first().map(|s| s.text.as_str()))?;
        sections.push(FormattedSection {
            text: text.into_owned(),
            scale: part.scale,
            text_color: part.color.as_deref().copied(),
            ..Default::default()
        });
    }
    Some(Arc::new(Formatted::new(sections)))
}

pub(in crate::compiler) fn refill(parts: &[Section], props: &Properties, out: &mut Formatted) -> Option<()> {
    if out.sections.len() != parts.len() {
        return None;
    }
    let mut first = None;
    for (part, section) in parts.iter().zip(&mut out.sections) {
        if section.image.is_some() || section.font_stack.is_some() || section.vertical_align.is_some() {
            return None;
        }
        let text = part.text(props, first)?;
        // Avoid retaining the high-water capacity of an unusually long field.
        if section.text.capacity() > 4096 && text.len() < section.text.capacity() / 4 {
            section.text = text.into_owned();
        } else {
            text.as_ref().clone_into(&mut section.text);
        }
        section.scale = part.scale;
        section.text_color = part.color.as_deref().copied();
        if first.is_none() {
            first = Some(section.text.as_str());
        }
    }
    Some(())
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    record!(Section { text, scale, color });
    variants!(Text {
        0 => Literal(a),
        1 => Field(a),
        2 => UnlessSameAsFirst(a),
        3 => Stringify(a),
    });
}
