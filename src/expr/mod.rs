//! Expression nodes, feature inputs and the tree evaluator.

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
mod bindings;
pub(crate) use bindings::TreeContext;
mod coercion;
mod context;
mod feature;
mod interpolation;
mod lookup;
mod sequence;
pub(crate) use coercion::{convert_property_array, rgba as rgba_value, valid_projection};
pub(crate) use context::ScanInput;
pub use context::{Environment, EvalContext, Globals};
pub use feature::{
    CanonicalTileId, EqualityKey, Feature, GeometryType, Properties, PropertyRef, PropertyString, TagRange, TagTable,
    TagValue,
};
use interpolation::lower_stop_index;
pub use interpolation::{ColorRamp, ColorStops, InterpolateNode, Interpolation};
pub(crate) use interpolation::{lerp_number, lerp_padding};
pub use lookup::Cases;
pub(crate) use lookup::{LiteralIndex, MAX_INLINE_ITEMS, number_case};

use super::intl::{self, Collator};
use super::types::{Type, is_subtype};
use super::value::*;
use alloc::borrow::Cow;
use alloc::sync::Arc;

/// An error produced while evaluating a compiled expression.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct RuntimeError {
    /// Description of the failed operation.
    pub message: String,
    /// Argument indices from the expression root to the failure. The root itself uses an empty path.
    pub path: String,
}

pub type EvalResult = Result<Value, RuntimeError>;

/// Maximum UTF-8 bytes in a string built by `concat`, `join` or `to-string`.
pub const MAX_BUILT_STRING: usize = 1 << 16;
/// Maximum number of strings returned by a single `split`.
pub const MAX_SPLIT_PARTS: usize = 1 << 16;
/// Budget for the estimated size of simultaneously cached `let` values.
pub const MAX_BOUND_BYTES: usize = 1 << 24;

// Size limits are powers of two. Show them in the unit they were chosen in.
fn size_text(bytes: usize) -> String {
    match bytes {
        b if b % (1 << 20) == 0 => format!("{} MiB", b >> 20),
        b if b % (1 << 10) == 0 => format!("{} KiB", b >> 10),
        b => format!("{b} bytes"),
    }
}

#[cold]
pub(crate) fn built_too_long(operator: &str, key: &str) -> RuntimeError {
    let limit = size_text(MAX_BUILT_STRING);
    runtime_error(
        format!(
            "\"{operator}\" would build a string longer than ml-style-vm's {limit} limit. Use shorter input strings."
        ),
        key,
    )
}

#[cold]
pub(crate) fn split_too_many(key: &str) -> RuntimeError {
    runtime_error(
        format!(
            "\"split\" would return more than ml-style-vm's limit of {MAX_SPLIT_PARTS} parts. \
             Split a shorter string or use a separator that occurs less often."
        ),
        key,
    )
}

#[cold]
pub(crate) fn bound_too_large(name: &str, key: &str) -> RuntimeError {
    let limit = size_text(MAX_BOUND_BYTES);
    runtime_error(
        format!(
            "The values bound by \"let\" exceed ml-style-vm's {limit} limit while evaluating \"{name}\". \
             Reduce the size of intermediate strings or arrays."
        ),
        key,
    )
}

#[cold]
pub(crate) fn runtime_error(message: impl Into<String>, path: &str) -> RuntimeError {
    RuntimeError { message: message.into(), path: path.into() }
}

pub type CompoundFn = fn(&TreeContext, &[Expr], &str) -> EvalResult;

// A comparison has the same tag in packed bytecode operands and archived trees.
// Keep the discriminants explicit so changing declaration order cannot change either encoding.
macro_rules! comparison_ops {
    ($($op:ident = $tag:literal => $symbol:tt),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[repr(u8)]
        #[cfg_attr(kani, derive(kani::Arbitrary))]
        pub enum CmpOp { $($op = $tag),+ }

        impl CmpOp {
            #[cfg(any(kani, debug_assertions, test, feature = "internal-verify-vm", feature = "archive"))]
            pub(crate) fn from_tag(tag: u8) -> Option<Self> {
                match tag { $($tag => Some(Self::$op),)+ _ => None }
            }

            // The verifier checks packed tags. Execute the same numeric comparison
            // in the interpreter and in constant folding, including unordered inputs.
            #[inline]
            pub(crate) fn test_tag(tag: u8, x: f64, y: f64) -> bool {
                match tag { $($tag => x $symbol y,)+ _ => false }
            }

            pub(crate) fn parse(name: &str) -> Option<Self> {
                match name { $(stringify!($symbol) => Some(Self::$op),)+ _ => None }
            }

            pub fn name(self) -> &'static str {
                match self { $(Self::$op => stringify!($symbol)),+ }
            }
        }

        #[cfg(feature = "archive")]
        variants!(CmpOp { $($tag => $op),+ });
    };
}

comparison_ops! {
    Eq = 0 => ==,
    Ne = 1 => !=,
    Lt = 2 => <,
    Gt = 3 => >,
    Le = 4 => <=,
    Ge = 5 => >=,
}

impl CmpOp {
    pub(crate) fn accepts(self, order: core::cmp::Ordering) -> bool {
        match self {
            Self::Eq => order.is_eq(),
            Self::Ne => order.is_ne(),
            Self::Lt => order.is_lt(),
            Self::Gt => order.is_gt(),
            Self::Le => order.is_le(),
            Self::Ge => order.is_ge(),
        }
    }

    pub fn is_order(self) -> bool {
        !matches!(self, CmpOp::Eq | CmpOp::Ne)
    }
}

#[derive(Debug, Clone)]
pub struct FormatSection {
    pub content: Expr,
    pub scale: Option<Expr>,
    pub font: Option<Expr>,
    pub text_color: Option<Expr>,
    pub vertical_align: Option<Expr>,
}

#[derive(Debug, Clone)]
pub struct Expr {
    pub ty: Type,
    pub node: Node,
}

#[derive(Debug, Clone)]
pub struct Binding {
    pub expression: Arc<Expr>,
    /// Whether several vars read the binding, so that its value is cached.
    pub referenced: bool,
}

#[derive(Debug, Clone)]
pub enum Node {
    Literal(Value),
    Compound {
        name: &'static str,
        evaluation: crate::compound::Evaluation,
        evaluator: crate::compound::Evaluator,
        args: Box<[Expr]>,
    },
    Assertion {
        args: Vec<Expr>,
        key: String,
    },
    Coercion {
        args: Vec<Expr>,
        key: String,
    },
    Let {
        bindings: Vec<Binding>,
        result: Box<Expr>,
    },
    Var {
        bound: Arc<Expr>,
        // Used only to describe a failure of the binding limit.
        name: Box<str>,
        key: String,
    },
    At {
        index: Box<Expr>,
        input: Box<Expr>,
        key: String,
    },
    In {
        needle: Box<Expr>,
        haystack: Box<Expr>,
        index: Option<Arc<LiteralIndex>>,
        key: String,
    },
    IndexOf {
        needle: Box<Expr>,
        haystack: Box<Expr>,
        from: Option<Box<Expr>>,
        index: Option<Arc<LiteralIndex>>,
        key: String,
    },
    Slice {
        input: Box<Expr>,
        begin: Box<Expr>,
        end: Option<Box<Expr>>,
        key: String,
    },
    Length {
        input: Box<Expr>,
        key: String,
    },
    Case {
        branches: Vec<(Expr, Expr)>,
        otherwise: Box<Expr>,
    },
    Match {
        input: Box<Expr>,
        cases: Cases,
        outputs: Vec<Expr>,
        otherwise: Box<Expr>,
    },
    Coalesce(Vec<Expr>),
    Step {
        input: Box<Expr>,
        labels: Vec<f64>,
        outputs: Vec<Expr>,
        key: String,
    },
    Interpolate(Arc<InterpolateNode>),
    Comparison {
        op: CmpOp,
        lhs: Box<Expr>,
        rhs: Box<Expr>,
        collator: Option<Box<Expr>>,
        key: String,
    },
    FixedCollator(Arc<Collator>),
    Collator {
        case_sensitive: Box<Expr>,
        diacritic_sensitive: Box<Expr>,
        locale: Option<Box<Expr>>,
    },
    Format(Vec<FormatSection>),
    NumberFormat {
        options_path: Box<str>,
        number: Box<Expr>,
        locale: Option<Box<Expr>>,
        currency: Option<Box<Expr>>,
        unit: Option<Box<Expr>>,
        min: Option<Box<Expr>>,
        max: Option<Box<Expr>>,
    },
    Image(Box<Expr>),
    GlobalState(String),
    Within {
        target: crate::spatial::WithinTarget,
    },
    Distance {
        target: crate::spatial::DistanceTarget,

        key: String,
    },
    Semiliteral(Vec<Expr>),
}

fn coalesce(args: &[Expr], ctx: &TreeContext) -> EvalResult {
    let mut requested = None;
    for (i, arg) in args.iter().enumerate() {
        // Defer allocating an image until a candidate is available. Literal
        // names can stay borrowed even when needed for the final fallback.
        let first = if let Node::Image(expr) = &arg.node {
            let name = expr.eval_text(ctx)?;
            if name.is_empty() {
                continue;
            }
            if ctx.has_image(&name) {
                return Ok(Value::ResolvedImage(Arc::new(ResolvedImage { name: name.into_owned(), available: true })));
            }
            requested.get_or_insert(name)
        } else {
            match arg.eval(ctx)? {
                Value::Null => continue,
                Value::ResolvedImage(img) if !img.available => {
                    requested.get_or_insert_with(|| Cow::Owned(Arc::unwrap_or_clone(img).name))
                }
                value => return Ok(value),
            }
        };
        // A trailing null skips this fallback, as does an empty image name.
        if i + 1 == args.len() {
            return Ok(Value::from(first.as_ref()));
        }
    }
    Ok(Value::Null)
}

impl Expr {
    // These leaves cannot fail or invoke callbacks. Inspect them without
    // cloning a shared string or materializing a dictionary value.
    pub(crate) fn borrowed_value<'a>(&'a self, ctx: &'a TreeContext) -> Option<PropertyRef<'a>> {
        match &self.node {
            Node::Literal(value) => Some(PropertyRef::from(value)),
            Node::Compound { evaluator: crate::compound::Evaluator::GetProperty(key), .. } => {
                Some(ctx.properties().and_then(|p| p.get(key)).unwrap_or(PropertyRef::Null))
            }
            _ => None,
        }
    }

    pub fn literal(ty: Type, v: Value) -> Expr {
        Expr { ty, node: Node::Literal(v) }
    }

    /// Numeric operands are type-checked during parsing. Preserve NaN for a
    /// missing numeric value without applying the conversions of `to-number`.
    pub(crate) fn eval_number(&self, ctx: &TreeContext) -> Result<f64, RuntimeError> {
        if matches!(self.node, Node::Compound { name: "zoom", .. }) {
            return Ok(ctx.environment.globals.zoom);
        }
        Ok(self.eval(ctx)?.as_f64().unwrap_or(f64::NAN))
    }

    /// Property names, delimiters and formatting options are often literal strings.
    pub(crate) fn eval_text(&self, ctx: &TreeContext) -> Result<Cow<'_, str>, RuntimeError> {
        match &self.node {
            Node::Literal(Value::String(s)) => Ok(Cow::Borrowed(s)),
            Node::Compound { name, args, evaluator: crate::compound::Evaluator::Call(_, key), .. }
                if *name == "concat" =>
            {
                crate::compound::concat(ctx, args, key).map(Cow::Owned)
            }
            _ => Ok(Cow::Owned(self.eval(ctx)?.to_js_string())),
        }
    }

    pub(crate) fn each_child(&self, mut visit: impl FnMut(&Expr)) {
        let _ = self.try_each_child_dyn(&mut |child| {
            visit(child);
            Some(())
        });
    }

    /// Visit immediate children in source order until the visitor returns None.
    /// Bindings are visited at their let expression, never through a var reference.
    pub(crate) fn try_each_child(&self, mut visit: impl FnMut(&Expr) -> Option<()>) -> Option<()> {
        self.try_each_child_dyn(&mut visit)
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn try_each_child_dyn(&self, visit: &mut dyn FnMut(&Expr) -> Option<()>) -> Option<()> {
        // Keep the children of Let and Coalesce in sync with find_zoom_curve,
        // which visits them directly to preserve diagnostic priority.
        match &self.node {
            Node::Literal(_)
            | Node::Var { .. }
            | Node::GlobalState(_)
            | Node::Within { .. }
            | Node::Distance { .. } => {}
            Node::Compound { args, .. } => {
                for e in args {
                    visit(e)?;
                }
            }
            Node::Assertion { args, .. }
            | Node::Coercion { args, .. }
            | Node::Coalesce(args)
            | Node::Semiliteral(args) => {
                for e in args {
                    visit(e)?;
                }
            }
            Node::Let { bindings, result } => {
                for binding in bindings {
                    visit(&binding.expression)?;
                }
                visit(result)?;
            }
            Node::At { index, input, .. } => {
                visit(index)?;
                visit(input)?;
            }
            Node::In { needle, haystack, .. } => {
                visit(needle)?;
                visit(haystack)?;
            }
            Node::IndexOf { needle, haystack, from, .. } => {
                visit(needle)?;
                visit(haystack)?;
                if let Some(e) = from {
                    visit(e)?;
                }
            }
            Node::Slice { input, begin, end, .. } => {
                visit(input)?;
                visit(begin)?;
                if let Some(e) = end {
                    visit(e)?;
                }
            }
            Node::Length { input, .. } => visit(input)?,
            Node::Case { branches, otherwise } => {
                for (t, o) in branches {
                    visit(t)?;
                    visit(o)?;
                }
                visit(otherwise)?;
            }
            Node::Match { input, outputs, otherwise, .. } => {
                visit(input)?;
                for e in outputs {
                    visit(e)?;
                }
                visit(otherwise)?;
            }
            Node::Step { input, outputs, .. } => {
                visit(input)?;
                for e in outputs {
                    visit(e)?;
                }
            }
            Node::Interpolate(n) => {
                visit(&n.input)?;
                for e in &n.outputs {
                    visit(e)?;
                }
            }
            Node::Comparison { lhs, rhs, collator, .. } => {
                visit(lhs)?;
                visit(rhs)?;
                if let Some(c) = collator {
                    visit(c)?;
                }
            }
            Node::FixedCollator(_) => {}
            Node::Collator { case_sensitive, diacritic_sensitive, locale } => {
                visit(case_sensitive)?;
                visit(diacritic_sensitive)?;
                if let Some(l) = locale {
                    visit(l)?;
                }
            }
            Node::Format(sections) => {
                for s in sections {
                    visit(&s.content)?;
                    for e in [&s.scale, &s.font, &s.text_color, &s.vertical_align].into_iter().flatten() {
                        visit(e)?;
                    }
                }
            }
            Node::NumberFormat { number, locale, currency, unit, min, max, .. } => {
                visit(number)?;
                for e in [locale, currency, unit, min, max].into_iter().flatten() {
                    visit(e)?;
                }
            }
            Node::Image(e) => visit(e)?,
        }
        Some(())
    }

    pub fn compound_name(&self) -> Option<&str> {
        if let Node::Compound { name, .. } = &self.node { Some(name) } else { None }
    }

    pub fn evaluate(&self, ctx: &EvalContext) -> EvalResult {
        self.eval(&TreeContext::new(ctx))
    }

    pub(crate) fn eval(&self, ctx: &TreeContext) -> EvalResult {
        match &self.node {
            Node::Literal(v) => Ok(v.clone()),
            Node::Compound { evaluator, args, .. } => evaluator.evaluate(ctx, args),
            Node::Var { bound, name, key } => bindings::resolve(bound, ctx, name, key),
            Node::Let { bindings, result } => {
                let _scope = bindings::Scope::enter(ctx, bindings);
                result.eval(ctx)
            }
            Node::Assertion { args, key } => {
                for (i, a) in args.iter().enumerate() {
                    let v = a.eval(ctx)?;
                    let t = v.type_of();
                    if is_subtype(&self.ty, &t) {
                        return Ok(v);
                    } else if i == args.len() - 1 {
                        return Err(runtime_error(
                            format!("Expected value to be of type {}, but found {t} instead.", self.ty),
                            key,
                        ));
                    }
                }
                Err(runtime_error(format!("The {} assertion requires at least one value.", self.ty), key))
            }
            Node::Coercion { args, key } => self.eval_coercion(ctx, args, key),
            Node::At { index, input, key } => sequence::at(ctx, index, input, key),
            Node::In { needle, haystack, index, key } => {
                sequence::contains(ctx, needle, haystack, index.as_deref(), key)
            }
            Node::IndexOf { needle, haystack, from, index, key } => {
                sequence::index_of(ctx, needle, haystack, from.as_deref(), index.as_deref(), key)
            }
            Node::Slice { input, begin, end, key } => sequence::slice(ctx, input, begin, end.as_deref(), key),
            Node::Length { input, key } => sequence::length(ctx, input, key),
            Node::Case { branches, otherwise } => {
                for (test, out) in branches {
                    if test.eval(ctx)?.is_truthy() {
                        return out.eval(ctx);
                    }
                }
                otherwise.eval(ctx)
            }
            Node::Match { input, cases, outputs, otherwise } => {
                let evaluated;
                let value = if let Some(property) = input.borrowed_value(ctx) {
                    property
                } else {
                    evaluated = input.eval(ctx)?;
                    PropertyRef::from(&evaluated)
                };
                let out = cases.find(value).map_or(&**otherwise, |i| &outputs[i]);
                out.eval(ctx)
            }
            Node::Coalesce(args) => coalesce(args, ctx),
            Node::Step { input, labels, outputs, key } => {
                if labels.len() == 1 {
                    return outputs[0].eval(ctx);
                }
                let v = input.eval_number(ctx)?;
                if v <= labels[0] {
                    return outputs[0].eval(ctx);
                }
                if v >= labels[labels.len() - 1] {
                    return outputs[labels.len() - 1].eval(ctx);
                }
                outputs[lower_stop_index(labels, v, key)?].eval(ctx)
            }
            Node::Interpolate(node) => node.evaluate(&self.ty, ctx),
            Node::Comparison { op, lhs, rhs, collator, key } => {
                if collator.is_none()
                    && !op.is_order()
                    && let Node::Literal(expected) = &rhs.node
                    && let Some(actual) = lhs.borrowed_value(ctx)
                {
                    return Ok(Value::Bool(actual.strict_eq(expected) == (*op == CmpOp::Eq)));
                }
                let l = lhs.eval(ctx)?;
                let r = rhs.eval(ctx)?;
                let untyped = lhs.ty == Type::Value || rhs.ty == Type::Value;
                if op.is_order()
                    && untyped
                    && !matches!((&l, &r), (Value::Number(_), Value::Number(_)) | (Value::String(_), Value::String(_)))
                {
                    return Err(ordering_error(*op, &l, &r, key));
                }
                if let Some(c) = collator {
                    let both_strings = matches!((&l, &r), (Value::String(_), Value::String(_)));
                    if !(!op.is_order() && untyped && !both_strings) {
                        let Value::Collator(c) = c.eval(ctx)? else { return Ok(Value::Bool(false)) };
                        let ord = c.compare(l.as_str().unwrap_or(""), r.as_str().unwrap_or(""));
                        return Ok(Value::Bool(op.accepts(ord)));
                    }
                }
                Ok(Value::Bool(compare_values(*op, &l, &r)))
            }
            Node::FixedCollator(c) => Ok(Value::Collator(c.clone())),
            Node::Collator { case_sensitive, diacritic_sensitive, locale } => Ok(Value::Collator(Arc::new(Collator {
                case_sensitive: case_sensitive.eval(ctx)?.is_truthy(),
                diacritic_sensitive: diacritic_sensitive.eval(ctx)?.is_truthy(),
                locale: match locale {
                    Some(l) => Some(l.eval(ctx)?.to_js_string()),
                    None => None,
                },
            }))),
            Node::Format(sections) => {
                let mut out = Vec::with_capacity(sections.len());
                for s in sections {
                    let content = s.content.eval(ctx)?;
                    let vertical_align = match &s.vertical_align {
                        Some(e) => Some(e.eval(ctx)?.to_js_string()),
                        None => None,
                    };
                    if let Value::ResolvedImage(img) = content {
                        out.push(FormattedSection {
                            text: String::new(),
                            image: Some(img),
                            scale: None,
                            font_stack: None,
                            text_color: None,
                            vertical_align,
                        });
                        continue;
                    }
                    let scale = match &s.scale {
                        Some(e) => Some(e.eval_number(ctx)?),
                        None => None,
                    };
                    let font_stack = match &s.font {
                        Some(e) => Some(match e.eval(ctx)? {
                            Value::Array(a) => Value::join_text(&a, ","),
                            v => v.to_js_string(),
                        }),
                        None => None,
                    };
                    let text_color = match &s.text_color {
                        Some(e) => match e.eval(ctx)? {
                            Value::Color(c) => Some(*c),
                            _ => None,
                        },
                        None => None,
                    };
                    out.push(FormattedSection {
                        text: content.to_js_string(),
                        image: None,
                        scale,
                        font_stack,
                        text_color,
                        vertical_align,
                    });
                }
                Ok(Value::Formatted(Arc::new(Formatted { sections: out })))
            }
            Node::NumberFormat { number, locale, currency, unit, min, max, options_path } => {
                let eval_precision = |e: &Option<Box<Expr>>| -> Result<Option<f64>, RuntimeError> {
                    e.as_ref().map(|e| e.eval_number(ctx)).transpose()
                };
                let locale = locale.as_deref().map(|e| e.eval_text(ctx)).transpose()?;
                let currency = currency.as_deref().map(|e| e.eval_text(ctx)).transpose()?;
                let unit = unit.as_deref().map(|e| e.eval_text(ctx)).transpose()?;
                let options = intl::NumberFormatOptions {
                    currency: currency.as_deref(),
                    unit: unit.as_deref(),
                    min_fraction_digits: eval_precision(min)?,
                    max_fraction_digits: eval_precision(max)?,
                };
                options.validate(locale.as_deref()).map_err(|message| runtime_error(message, options_path))?;
                Ok(Value::from(intl::format_number(number.eval_number(ctx)?, &options)))
            }
            Node::Image(e) => Ok(ctx.resolve_image(e.eval_text(ctx)?.into_owned())),
            Node::GlobalState(key) => {
                Ok(ctx.environment.globals.lookup_state(key, ctx.environment.globals.state_defaults.as_deref()).clone())
            }
            Node::Within { target } => {
                let row = ctx.spatial.ok_or_else(|| runtime_error("Missing spatial evaluator for 'within'.", ""))?;
                row.host
                    .within(ctx.spatial_index(row.index), target)
                    .map(Value::Bool)
                    .map_err(|_| runtime_error("Failed to prepare 'within' target.", ""))
            }
            Node::Distance { target, key } => {
                let row = ctx.spatial.ok_or_else(|| runtime_error("Missing spatial evaluator for 'distance'.", key))?;
                row.host.distance(ctx.spatial_index(row.index), target).map(Value::Number).map_err(
                    |error| match error {
                        crate::spatial::SpatialError::MissingPoint => {
                            runtime_error("A geometry is missing a point required by 'distance'.", key)
                        }
                        crate::spatial::SpatialError::PreparationFailed => {
                            runtime_error("Failed to prepare 'distance' target.", key)
                        }
                    },
                )
            }
            Node::Semiliteral(items) => Ok(Value::Array(items.iter().map(|e| e.eval(ctx)).collect::<Result<_, _>>()?)),
        }
    }
}

#[cold]
fn ordering_error(op: CmpOp, lhs: &Value, rhs: &Value, key: &str) -> RuntimeError {
    runtime_error(
        format!(
            "Expected arguments for \"{}\" to be (string, string) or (number, number), but found ({}, {}) instead.",
            op.name(),
            lhs.type_of().kind(),
            rhs.type_of().kind()
        ),
        key,
    )
}

pub(crate) fn compare_values(op: CmpOp, left: &Value, right: &Value) -> bool {
    match op {
        CmpOp::Eq => left.strict_eq(right),
        CmpOp::Ne => !left.strict_eq(right),
        _ => match (left, right) {
            (Value::Number(a), Value::Number(b)) => a.partial_cmp(b).is_some_and(|order| op.accepts(order)),
            (Value::String(a), Value::String(b)) => op.accepts(js_string_cmp(a, b)),
            _ => false,
        },
    }
}

/// ECMAScript orders strings by UTF-16 code units, including surrogate pairs.
/// Compiled string ordering must use the same comparison as the tree evaluator.
pub(crate) fn js_string_cmp(a: &str, b: &str) -> core::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() { a.cmp(b) } else { a.encode_utf16().cmp(b.encode_utf16()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tree_branches_compare_borrowed_values_without_coercing_types() {
        use serde_json::json;
        let table = Arc::new(TagTable::new(
            vec!["k".into()],
            vec![Value::from("1"), Value::Number(1.), Value::Null],
            vec![0, 0, 0, 1, 0, 2],
        ));
        let input = json!([
            "case",
            ["==", ["get", "k"], "1"],
            "text",
            ["!=", ["get", "k"], null],
            ["match", ["get", "k"], 1, "number", "other"],
            "missing"
        ]);
        let expr = crate::compile_expression(&input, &serde_json::Value::Null, None).unwrap();
        for (range, expected) in [(0..2, "text"), (2..4, "number"), (4..6, "missing"), (6..6, "missing")] {
            let tags = Properties::tags(table.clone(), range);
            for properties in [Properties::Object(tags.to_object()), tags] {
                let feature = Feature::new(properties);
                assert_eq!(expr.eval_tree(&EvalContext::new(&feature)).unwrap().as_str(), Some(expected));
            }
        }
        assert_eq!(expr.eval_tree(&EvalContext::default()).unwrap().as_str(), Some("missing"));
    }

    #[test]
    fn tree_zoom_step_preserves_boundaries_and_nan_error() {
        let input = serde_json::json!(["step", ["zoom"], 1, 5, 2, 8, 3]);
        let expr = crate::compile_expression(&input, &serde_json::Value::Null, None).unwrap();
        for (zoom, expected) in [(4.9, 1.), (5., 2.), (8., 3.)] {
            assert_eq!(expr.eval_tree(&EvalContext::at_zoom(zoom)).unwrap().as_f64(), Some(expected));
        }
        assert!(expr.eval_tree(&EvalContext::at_zoom(f64::NAN)).is_err());
    }

    #[cfg(feature = "archive")]
    #[test]
    fn restored_match_requires_sorted_labels_even_with_valid_output_indices() {
        use serde_json::json;
        for input in
            [json!(["match", ["get", "k"], "b", 1, "a", 2, 3]), json!(["match", ["get", "k"], 2, 1, -0.0, 2, 3])]
        {
            let mut node = crate::compile_expression(&input, &serde_json::Value::Null, None).unwrap().expr.node;
            assert!(node.check_archive());
            let Node::Match { cases, .. } = &mut node else { panic!("expected match") };
            match cases {
                Cases::Numbers(labels) => alloc::sync::Arc::make_mut(labels).reverse(),
                Cases::Strings(labels) => labels.reverse(),
            }
            assert!(!node.check_archive());
        }
    }

    #[test]
    fn stopping_in_a_match_arm_skips_later_arms_and_fallback() {
        let input = serde_json::json!(["match", ["get", "k"], "a", 1, "b", 2, 3]);
        let expr = crate::compile_expression(&input, &serde_json::Value::Null, None).unwrap();
        let mut visited = 0;
        let result = expr.expr.try_each_child(|child| {
            visited += 1;
            (!matches!(child.node, Node::Literal(_))).then_some(())
        });
        assert_eq!(result, None);
        assert_eq!(visited, 2);
        let mut all = 0;
        expr.expr.each_child(|_| all += 1);
        assert_eq!(all, 4);
    }
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Corrupt, Reader, Result, Wire, Writer};

    record!(FormatSection { content, scale, font, text_color, vertical_align });

    record!(Expr { ty, node });

    record!(Binding { expression, referenced });

    impl Wire for Node {
        fn put(&self, w: &mut Writer) -> Result<()> {
            match self {
                Self::Literal(a) => {
                    w.put(&0u8)?;
                    w.put(a)?;
                }
                Self::Compound { name, evaluator, args, .. } => {
                    w.put(&1u8)?;
                    w.put_str(name)?;
                    let (_, def) = crate::compound::definition(name).ok_or(Corrupt)?;
                    let index = def
                        .overloads
                        .iter()
                        .position(|o| {
                            o.signature.accepts_arity(args.len())
                                && args
                                    .iter()
                                    .enumerate()
                                    .all(|(i, a)| crate::types::is_subtype(o.signature.parameter(i), &a.ty))
                        })
                        .ok_or(Corrupt)?;
                    w.put(&index)?;
                    let key = match evaluator {
                        crate::compound::Evaluator::Call(_, k) => k.as_ref(),
                        _ => "",
                    };
                    w.put_str(key)?;
                    w.put(args)?;
                }
                Self::Assertion { args, key } => {
                    w.put(&2u8)?;
                    w.put(args)?;
                    w.put(key)?;
                }
                Self::Coercion { args, key } => {
                    w.put(&3u8)?;
                    w.put(args)?;
                    w.put(key)?;
                }
                Self::Let { bindings, result } => {
                    w.put(&4u8)?;
                    w.put(bindings)?;
                    w.put(result)?;
                }
                Self::Var { bound, name, key } => {
                    w.put(&5u8)?;
                    w.put(bound)?;
                    w.put(name)?;
                    w.put(key)?;
                }
                Self::At { index, input, key } => {
                    w.put(&6u8)?;
                    w.put(index)?;
                    w.put(input)?;
                    w.put(key)?;
                }
                Self::In { needle, haystack, key, .. } => {
                    w.put(&7u8)?;
                    w.put(needle)?;
                    w.put(haystack)?;
                    w.put(key)?;
                }
                Self::IndexOf { needle, haystack, from, key, .. } => {
                    w.put(&8u8)?;
                    w.put(needle)?;
                    w.put(haystack)?;
                    w.put(from)?;
                    w.put(key)?;
                }
                Self::Slice { input, begin, end, key } => {
                    w.put(&9u8)?;
                    w.put(input)?;
                    w.put(begin)?;
                    w.put(end)?;
                    w.put(key)?;
                }
                Self::Length { input, key } => {
                    w.put(&10u8)?;
                    w.put(input)?;
                    w.put(key)?;
                }
                Self::Case { branches, otherwise } => {
                    w.put(&11u8)?;
                    w.put(branches)?;
                    w.put(otherwise)?;
                }
                Self::Match { input, cases, outputs, otherwise } => {
                    w.put(&12u8)?;
                    w.put(input)?;
                    w.put(cases)?;
                    w.put(outputs)?;
                    w.put(otherwise)?;
                }
                Self::Coalesce(a) => {
                    w.put(&13u8)?;
                    w.put(a)?;
                }
                Self::Step { input, labels, outputs, key } => {
                    w.put(&14u8)?;
                    w.put(input)?;
                    w.put(labels)?;
                    w.put(outputs)?;
                    w.put(key)?;
                }
                Self::Interpolate(a) => {
                    w.put(&15u8)?;
                    w.put(a)?;
                }
                Self::Comparison { op, lhs, rhs, collator, key } => {
                    w.put(&16u8)?;
                    w.put(op)?;
                    w.put(lhs)?;
                    w.put(rhs)?;
                    w.put(collator)?;
                    w.put(key)?;
                }
                Self::FixedCollator(a) => {
                    w.put(&17u8)?;
                    w.put(a)?;
                }
                Self::Collator { case_sensitive, diacritic_sensitive, locale } => {
                    w.put(&18u8)?;
                    w.put(case_sensitive)?;
                    w.put(diacritic_sensitive)?;
                    w.put(locale)?;
                }
                Self::Format(a) => {
                    w.put(&19u8)?;
                    w.put(a)?;
                }
                Self::NumberFormat { options_path, number, locale, currency, unit, min, max } => {
                    w.put(&20u8)?;
                    w.put(options_path)?;
                    w.put(number)?;
                    w.put(locale)?;
                    w.put(currency)?;
                    w.put(unit)?;
                    w.put(min)?;
                    w.put(max)?;
                }
                Self::Image(a) => {
                    w.put(&21u8)?;
                    w.put(a)?;
                }
                Self::GlobalState(a) => {
                    w.put(&22u8)?;
                    w.put(a)?;
                }
                Self::Within { target, .. } => {
                    w.put(&23u8)?;
                    w.put(&target.0)?;
                }
                Self::Distance { target, key, .. } => {
                    w.put(&24u8)?;
                    w.put(target.0.as_ref())?;
                    w.put(key)?;
                }
                Self::Semiliteral(a) => {
                    w.put(&25u8)?;
                    w.put(a)?;
                }
            }
            Ok(())
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let node = match r.get::<u8>()? {
                0 => Self::Literal(r.get()?),
                1 => {
                    let s = r.get::<Arc<str>>()?;
                    let (name, def) = crate::compound::definition(&s).ok_or(Corrupt)?;
                    let o = def.overloads.get(r.get::<usize>()?).ok_or(Corrupt)?;
                    let key = r.get::<String>()?;
                    let args = r.get::<Box<[Expr]>>()?;
                    if !o.signature.accepts_arity(args.len())
                        || !args
                            .iter()
                            .enumerate()
                            .all(|(i, a)| crate::types::is_subtype(o.signature.parameter(i), &a.ty))
                    {
                        return Err(Corrupt);
                    }
                    let evaluator = crate::compound::Evaluator::prepare(name, &args, o.call, || key);
                    Self::Compound { name, evaluation: o.evaluation, evaluator, args }
                }
                2 => Self::Assertion { args: r.get()?, key: r.get()? },
                3 => Self::Coercion { args: r.get()?, key: r.get()? },
                4 => Self::Let { bindings: r.get()?, result: r.get()? },
                5 => Self::Var { bound: r.get()?, name: r.get()?, key: r.get()? },
                6 => Self::At { index: r.get()?, input: r.get()?, key: r.get()? },
                7 => {
                    let needle = r.get()?;
                    let haystack: Box<Expr> = r.get()?;
                    let index = LiteralIndex::build(&haystack);
                    Self::In { needle, haystack, index, key: r.get()? }
                }
                8 => {
                    let needle = r.get()?;
                    let haystack: Box<Expr> = r.get()?;
                    let from: Option<Box<Expr>> = r.get()?;
                    let index = LiteralIndex::for_index_of(&haystack, from.as_deref());
                    Self::IndexOf { needle, haystack, from, index, key: r.get()? }
                }
                9 => Self::Slice { input: r.get()?, begin: r.get()?, end: r.get()?, key: r.get()? },
                10 => Self::Length { input: r.get()?, key: r.get()? },
                11 => Self::Case { branches: r.get()?, otherwise: r.get()? },
                12 => Self::Match { input: r.get()?, cases: r.get()?, outputs: r.get()?, otherwise: r.get()? },
                13 => Self::Coalesce(r.get()?),
                14 => Self::Step { input: r.get()?, labels: r.get()?, outputs: r.get()?, key: r.get()? },
                15 => Self::Interpolate(r.get()?),
                16 => {
                    Self::Comparison { op: r.get()?, lhs: r.get()?, rhs: r.get()?, collator: r.get()?, key: r.get()? }
                }
                17 => Self::FixedCollator(r.get()?),
                18 => Self::Collator { case_sensitive: r.get()?, diacritic_sensitive: r.get()?, locale: r.get()? },
                19 => Self::Format(r.get()?),
                20 => Self::NumberFormat {
                    options_path: r.get()?,
                    number: r.get()?,
                    locale: r.get()?,
                    currency: r.get()?,
                    unit: r.get()?,
                    min: r.get()?,
                    max: r.get()?,
                },
                21 => Self::Image(r.get()?),
                22 => Self::GlobalState(r.get()?),
                23 => Self::Within { target: crate::spatial::WithinTarget(r.get()?) },
                24 => Self::Distance {
                    target: crate::spatial::DistanceTarget(alloc::sync::Arc::new(r.get()?)),

                    key: r.get()?,
                },
                25 => Self::Semiliteral(r.get()?),
                _ => return Err(Corrupt),
            };
            if !node.check_archive() {
                return Err(Corrupt);
            }
            Ok(node)
        }
    }

    impl Node {
        pub(crate) fn check_archive(&self) -> bool {
            match self {
                Self::Match { outputs, cases, .. } => cases.valid(outputs.len()),
                Self::Step { outputs, labels, .. } => !labels.is_empty() && labels.len() == outputs.len(),
                _ => true,
            }
        }
    }
}
