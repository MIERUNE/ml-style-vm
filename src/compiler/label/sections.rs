//! Fixed-scale text runs. Keep each section, including empty strings, so the
//! renderer sees the same run boundaries and overrides as the tree evaluator.
use super::{CmpOp, Expr, Node, Type, Value, literal_string, property_key};
use crate::expr::FormatSection;
use crate::value::{Formatted, FormattedSection};
use crate::{MAX_BOUND_BYTES, Properties, PropertyRef};
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;

#[derive(Debug)]
pub(crate) struct Section {
    text: Text,
    scale: Option<f64>,
}

#[derive(Debug)]
enum Text {
    Literal(Arc<str>),
    Field(Arc<str>),
    UnlessSameAsFirst(Arc<str>),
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
    if let Node::Case { branches, otherwise } = &e.node {
        let [(test, same)] = branches.as_slice() else { return None };
        let Node::Comparison { op: CmpOp::Eq, lhs, rhs, collator: None, .. } = &test.node else { return None };
        let key = field_or_empty(otherwise)?;
        if literal_string(same)?.is_empty() && field(lhs)? == first? && field(rhs)? == key {
            return Some(Text::UnlessSameAsFirst(key.clone()));
        }
        return None;
    }
    field(e).or_else(|| field_or_empty(e)).cloned().map(Text::Field)
}

pub(super) fn compile(parts: &[FormatSection]) -> Option<Vec<Section>> {
    let first = field(&parts.first()?.content);
    let mut sections = Vec::with_capacity(parts.len());
    for part in parts {
        if part.font.is_some() || part.text_color.is_some() || part.vertical_align.is_some() {
            return None;
        }
        let scale = match &part.scale {
            None => None,
            Some(Expr { node: Node::Literal(Value::Number(n)), .. }) => Some(*n),
            _ => return None,
        };
        sections.push(Section { text: compile_text(&part.content, first)?, scale });
    }
    Some(sections)
}

fn read<'a>(props: &'a Properties, key: &str) -> Option<&'a str> {
    match props.get(key) {
        None | Some(PropertyRef::Null) => Some(""),
        Some(value) => {
            let s = value.as_str()?;
            // At most one cached let binding. Defer to the tree for its
            // original size error and path if this field could exceed it.
            (s.len() <= MAX_BOUND_BYTES - size_of::<Value>()).then_some(s)
        }
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
pub(super) fn evaluate(parts: &[Section], props: &Properties) -> Option<Arc<Formatted>> {
    let mut sections = Vec::<FormattedSection>::with_capacity(parts.len());
    for part in parts {
        let text = match &part.text {
            Text::Literal(s) => s.as_ref(),
            Text::Field(key) => read(props, key)?,
            Text::UnlessSameAsFirst(key) => {
                let s = read(props, key)?;
                // Null and "" compare differently, but either way the second
                // section is empty when both render as empty strings.
                if s == sections.first()?.text { "" } else { s }
            }
        };
        sections.push(FormattedSection { text: text.to_string(), scale: part.scale, ..Default::default() });
    }
    Some(Arc::new(Formatted::new(sections)))
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    record!(Section { text, scale });
    variants!(Text {
        0 => Literal(a),
        1 => Field(a),
        2 => UnlessSameAsFirst(a),
    });
}
