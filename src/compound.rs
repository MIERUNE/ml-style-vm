//! Operator signatures and implementations used by the expression tree.

use super::expr::*;
use super::types::Type;
use super::value::*;
use crate::Dependencies;
use crate::math;
use crate::value::number::{js_max, js_min, js_pow};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// The style expression rounds ties away from zero and preserves signed zero.
fn style_round(value: f64) -> f64 {
    js_round(value.abs()).copysign(value)
}

pub enum Sig {
    Fixed(Vec<Type>),
    Varargs(Type),
}

impl Sig {
    pub fn accepts_arity(&self, count: usize) -> bool {
        match self {
            Self::Fixed(parameters) => parameters.len() == count,
            Self::Varargs(_) => true,
        }
    }

    // Fixed signatures are checked for arity before visiting operands.
    pub fn parameter(&self, index: usize) -> &Type {
        match self {
            Self::Fixed(parameters) => &parameters[index],
            Self::Varargs(parameter) => parameter,
        }
    }
}

impl core::fmt::Display for Sig {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Sig::Fixed(p) => write!(f, "({})", p.iter().map(|t| t.to_string()).collect::<Vec<_>>().join(", ")),
            Sig::Varargs(t) => write!(f, "({t}...)"),
        }
    }
}

pub struct Definition {
    pub ty: Type,
    pub overloads: Vec<Overload>,
}

pub struct Overload {
    pub signature: Sig,
    pub evaluation: Evaluation,
    pub call: CompoundFn,
}

/// Direct inputs only. The dependency walk also visits all operands.
#[derive(Debug, Clone, Copy)]
pub enum Evaluation {
    Pure,
    /// Keep evaluation errors in the selected branch, even with literal operands.
    Deferred,
    Reads(Dependencies),
}

impl Evaluation {
    pub fn dependencies(self) -> Dependencies {
        match self {
            Self::Pure | Self::Deferred => Dependencies::default(),
            Self::Reads(inputs) => inputs,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) enum Evaluator {
    Call(CompoundFn, Box<str>),
    GetProperty(Arc<str>),
    HasProperty(Arc<str>),
    PropertyIn(Arc<LiteralIndex>),
    IdIn(Arc<LiteralIndex>),
    TypeIn(Arc<LiteralIndex>),
}

impl Evaluator {
    pub(crate) fn prepare(name: &str, args: &[Expr], f: CompoundFn, key: impl FnOnce() -> String) -> Self {
        let indexed = match (name, args) {
            ("get" | "has" | "filter-has", [Expr { node: Node::Literal(Value::String(key)), .. }]) => {
                return if name == "get" { Self::GetProperty(key.clone()) } else { Self::HasProperty(key.clone()) };
            }
            ("filter-in-small" | "filter-in-large", [_, list]) => LiteralIndex::build(list).map(Self::PropertyIn),
            ("filter-id-in", [list]) => LiteralIndex::build(list).map(Self::IdIn),
            ("filter-type-in", [list]) => LiteralIndex::build(list).map(Self::TypeIn),
            _ => None,
        };
        indexed.unwrap_or_else(|| Self::Call(f, key().into_boxed_str()))
    }

    #[inline]
    pub(crate) fn evaluate(&self, ctx: &TreeContext, args: &[Expr]) -> EvalResult {
        let hit = match self {
            Self::Call(f, key) => return f(ctx, args, key),
            Self::GetProperty(key) => return Ok(feature_property(ctx, key)),
            Self::HasProperty(key) => has_feature_property(ctx, key),
            Self::PropertyIn(index) | Self::IdIn(index) => {
                let value = if matches!(self, Self::IdIn(_)) {
                    ctx.feature_id()
                } else {
                    ctx.properties().and_then(|p| p.get(&filter_key(&args[0])))
                };
                match value {
                    Some(PropertyRef::String(s)) => index.string_position(&s).is_some(),
                    Some(PropertyRef::Number(n)) => index.position(&Value::Number(n)).is_some(),
                    _ => false,
                }
            }
            Self::TypeIn(index) => ctx.geometry_type().and_then(|ty| index.string_position(ty.as_str())).is_some(),
        };
        Ok(Value::Bool(hit))
    }
}

pub(crate) fn concat(ctx: &TreeContext, args: &[Expr], key: &str) -> Result<String, RuntimeError> {
    let mut out = String::new();
    for arg in args {
        // Stream a nested to-string into the same buffer. Its own byte limit
        // takes precedence over the limit on the complete concatenation.
        let (arg, conversion) = match &arg.node {
            Node::Coercion { args, key } if arg.ty == Type::String && args.len() == 1 => (&args[0], Some(key)),
            _ => (arg, None),
        };
        let evaluated;
        let value = if let Some(value) = arg.borrowed_value(ctx) {
            value
        } else {
            evaluated = arg.eval(ctx)?;
            PropertyRef::from(&evaluated)
        };
        if let Some(path) = conversion
            && !matches!(value, PropertyRef::String(_))
        {
            let limit = out.len() + MAX_BUILT_STRING;
            value.try_append_text(&mut out, limit).ok_or_else(|| built_too_long("to-string", path))?;
            if out.len() > MAX_BUILT_STRING {
                return Err(built_too_long("concat", key));
            }
        } else {
            value.try_append_text(&mut out, MAX_BUILT_STRING).ok_or_else(|| built_too_long("concat", key))?;
        }
    }
    Ok(out)
}

// Legacy filters compare against literal operands without evaluating them.
fn filter_literal(operand: &Expr) -> &Value {
    match &operand.node {
        Node::Literal(value) => value,
        _ => &Value::Null,
    }
}

/// Avoid allocating a temporary key for a literal string argument.
fn filter_key(e: &Expr) -> alloc::borrow::Cow<'_, str> {
    match &e.node {
        Node::Literal(Value::String(k)) => alloc::borrow::Cow::Borrowed(k),
        _ => alloc::borrow::Cow::Owned(filter_literal(e).to_js_string()),
    }
}

fn object_property(obj: &Object, key: &str) -> Value {
    obj.get(key).cloned().unwrap_or(Value::Null)
}

fn rgba(ctx: &TreeContext, a: &[Expr], key: &str) -> EvalResult {
    let r = a[0].eval(ctx)?;
    let g = a[1].eval(ctx)?;
    let b = a[2].eval(ctx)?;
    let alpha = match a.get(3) {
        Some(e) => e.eval(ctx)?,
        None => Value::Number(1.0),
    };
    let values = [r, g, b, alpha];
    rgba_value(&values).map_err(|e| runtime_error(e.message(&values), key))
}

/// Legacy filters also order booleans. Expression comparisons reject them.
fn compare_filter_values(a: &Value, b: &Value, op: CmpOp) -> bool {
    match (a, b) {
        (Value::Bool(x), Value::Bool(y)) => op.accepts(x.cmp(y)),
        _ => compare_values(op, a, b),
    }
}

fn legacy_filter_property(ctx: &TreeContext, k: &Expr) -> Value {
    feature_property(ctx, &filter_key(k))
}

fn feature_property(ctx: &TreeContext, key: &str) -> Value {
    ctx.properties().and_then(|p| p.get(key)).map(crate::PropertyRef::to_value).unwrap_or(Value::Null)
}

fn has_feature_property(ctx: &TreeContext, key: &str) -> bool {
    ctx.properties().is_some_and(|p| p.contains_key(key))
}

// MapLibre reads these globals as `angle || 0`, including for negative zero.
fn camera_angle(value: f64) -> Value {
    Value::Number(if value == 0. || value.is_nan() { 0. } else { value })
}

fn feature_id(ctx: &TreeContext) -> Value {
    ctx.feature_id().map(PropertyRef::to_value).unwrap_or(Value::Null)
}

fn geometry_type(ctx: &TreeContext) -> Value {
    ctx.geometry_type().map_or(Value::Null, |ty| Value::from(ty.as_str()))
}

fn feature_properties(ctx: &TreeContext) -> Arc<Object> {
    ctx.properties().map(|p| p.to_object()).unwrap_or_default()
}

const NUMBER: Type = Type::Number;
const STRING: Type = Type::String;
const BOOLEAN: Type = Type::Boolean;
const VALUE: Type = Type::Value;
const OBJECT: Type = Type::Object;
const COLOR: Type = Type::Color;
const ERROR: Type = Type::Error;
const COLLATOR: Type = Type::Collator;

// Array types own their element types. Build each signature once, on first use.
macro_rules! definitions {
    ($name:expr, $($($pattern:literal)|+ => $definition:expr),+ $(,)?) => {
        match $name {
            $($($pattern => {
                static DEF: crate::sync::LazyLock<Definition> = crate::sync::LazyLock::new(|| $definition);
                Some(($pattern, &*DEF))
            },)+)+
            _ => None,
        }
    };
}

// Keep the parser, tree evaluator and bytecode compiler on the same list of
// unary functions. Minus has a separate definition because it is overloaded.
macro_rules! unary_math {
    ($($name:literal => $op:ident: $f:expr),+ $(,)?) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub(crate) enum Unary {
            Neg,
            $($op,)+
        }

        impl Unary {
            pub(crate) fn from_name(name: &str) -> Option<Self> {
                match name {
                    "-" => Some(Self::Neg),
                    $($name => Some(Self::$op),)+
                    _ => None,
                }
            }

            #[inline]
            pub(crate) fn apply(self, x: f64) -> f64 {
                match self {
                    Self::Neg => -x,
                    $(Self::$op => ($f)(x),)+
                }
            }

            fn definition(name: &str) -> Option<(&'static str, &'static Definition)> {
                definitions! {
                    name,
                    $($name => one(Evaluation::Pure, NUMBER, vec![NUMBER], |ctx, args, _| {
                        Ok(Value::Number(Unary::$op.apply(args[0].eval_number(ctx)?)))
                    }),)+
                }
            }
        }
    };
}

fn overload(evaluation: Evaluation, signature: Sig, call: CompoundFn) -> Overload {
    Overload { signature, evaluation, call }
}

/// The result of `split` before it becomes an array.
pub(crate) enum Split {
    /// The text does not contain the delimiter and is its own single part.
    Whole(Value),
    Parts(Vec<Value>),
}

/// The operands and error path of a `split` call. `join` and `at` consume the
/// parts directly, so that a text without the delimiter passes through unchanged.
pub(crate) fn split_call(e: &Expr) -> Option<(&[Expr], &str)> {
    match &e.node {
        Node::Compound { name, args, evaluator: Evaluator::Call(_, key), .. } if *name == "split" => Some((args, key)),
        _ => None,
    }
}

pub(crate) fn split(ctx: &TreeContext, a: &[Expr], key: &str) -> Result<Split, RuntimeError> {
    let whole = match a[0].eval(ctx)? {
        text @ Value::String(_) => text,
        other => Value::from(other.to_js_string()),
    };
    let delim = a[1].eval_text(ctx)?;
    let text = whole.as_str().unwrap_or_default();
    if !delim.is_empty() && !text.contains(delim.as_ref()) {
        return Ok(Split::Whole(whole));
    }
    // Short inputs cannot exceed the part limit. For longer ones
    // check only as far as the first excess part before allocating.
    if text.len() >= MAX_SPLIT_PARTS {
        let too_many = if delim.is_empty() {
            text.chars().nth(MAX_SPLIT_PARTS).is_some()
        } else {
            text.split(delim.as_ref()).nth(MAX_SPLIT_PARTS).is_some()
        };
        if too_many {
            return Err(split_too_many(key));
        }
    }
    Ok(Split::Parts(if delim.is_empty() {
        text.chars().map(|c| Value::from(c.to_string())).collect()
    } else {
        text.split(delim.as_ref()).map(Value::from).collect()
    }))
}

fn one(evaluation: Evaluation, ty: Type, sig: Vec<Type>, f: CompoundFn) -> Definition {
    Definition { ty, overloads: vec![overload(evaluation, Sig::Fixed(sig), f)] }
}

unary_math! {
    "abs" => Abs: f64::abs,
    "sqrt" => Sqrt: math::sqrt,
    "floor" => Floor: math::floor,
    "ceil" => Ceil: math::ceil,
    "round" => Round: style_round,
    "ln" => Ln: math::ln,
    "log2" => Log2: |x: f64| math::ln(x) / core::f64::consts::LN_2,
    "log10" => Log10: |x: f64| math::ln(x) / core::f64::consts::LN_10,
    "sin" => Sin: math::sin,
    "cos" => Cos: math::cos,
    "tan" => Tan: math::tan,
    "asin" => Asin: math::asin,
    "acos" => Acos: math::acos,
    "atan" => Atan: math::atan,
}

pub fn definition(name: &str) -> Option<(&'static str, &'static Definition)> {
    use Dependencies as D;
    use Evaluation::{Deferred, Pure, Reads};

    fn va(evaluation: Evaluation, ty: Type, t: Type, f: CompoundFn) -> Definition {
        Definition { ty, overloads: vec![overload(evaluation, Sig::Varargs(t), f)] }
    }
    definitions! {
        name,
        "error" => one(Deferred, ERROR, vec![STRING], |ctx, a, key| Err(runtime_error(a[0].eval_text(ctx)?, key))),
        "typeof" => one(Pure, STRING, vec![VALUE], |ctx, a, _| Ok(Value::from(a[0].eval(ctx)?.type_of().to_string()))),
        "to-rgba" => one(Pure, Type::array(NUMBER, Some(4)), vec![COLOR], |ctx, a, _| {
            let Value::Color(c) = a[0].eval(ctx)? else { return Ok(Value::Null) };
            let [r, g, b, al] = c.rgba();
            Ok(Value::Array(Arc::new([
                Value::Number(r * 255.0),
                Value::Number(g * 255.0),
                Value::Number(b * 255.0),
                Value::Number(al),
            ])))
        }),
        "rgb" => one(Pure, COLOR, vec![NUMBER, NUMBER, NUMBER], rgba),
        "rgba" => one(Pure, COLOR, vec![NUMBER, NUMBER, NUMBER, NUMBER], rgba),
        "has" => Definition {
            ty: BOOLEAN,
            overloads: vec![
                overload(Reads(D::FEATURE_PROPERTIES), Sig::Fixed(vec![STRING]), |ctx, a, _| {
                    let k = a[0].eval_text(ctx)?;
                    Ok(Value::Bool(has_feature_property(ctx, &k)))
                }),
                overload(Pure, Sig::Fixed(vec![STRING, OBJECT]), |ctx, a, _| {
                    let k = a[0].eval_text(ctx)?;
                    Ok(Value::Bool(matches!(a[1].eval(ctx)?, Value::Object(o) if o.contains_key(&k))))
                }),
            ],
        },
        "get" => Definition {
            ty: VALUE,
            overloads: vec![
                overload(Reads(D::FEATURE_PROPERTIES), Sig::Fixed(vec![STRING]), |ctx, a, _| {
                    let k = a[0].eval_text(ctx)?;
                    Ok(feature_property(ctx, &k))
                }),
                overload(Pure, Sig::Fixed(vec![STRING, OBJECT]), |ctx, a, _| {
                    let k = a[0].eval_text(ctx)?;
                    Ok(match a[1].eval(ctx)? {
                        Value::Object(o) => object_property(&o, &k),
                        _ => Value::Null,
                    })
                }),
            ],
        },
        "feature-state" => one(Reads(D::FEATURE_STATE), VALUE, vec![STRING], |ctx, a, _| {
            let k = a[0].eval_text(ctx)?;
            Ok(ctx.feature_state.map_or(Value::Null, |st| object_property(st, &k)))
        }),
        "properties" => one(Reads(D::FEATURE_PROPERTIES), OBJECT, vec![], |ctx, _, _| Ok(Value::Object(feature_properties(ctx)))),
        "geometry-type" => one(Reads(D::GEOMETRY_TYPE), STRING, vec![], |ctx, _, _| Ok(geometry_type(ctx))),
        "id" => one(Reads(D::FEATURE_ID), VALUE, vec![], |ctx, _, _| Ok(feature_id(ctx))),
        "distance-from-camera" => one(Reads(D::DISTANCE_FROM_CAMERA), NUMBER, vec![], |ctx, _, _| {
            Ok(Value::Number(ctx.environment.globals.distance_from_camera))
        }),
        "pitch" => one(Reads(D::PITCH), NUMBER, vec![], |ctx, _, _| Ok(camera_angle(ctx.environment.globals.pitch))),
        "bearing" => one(Reads(D::BEARING), NUMBER, vec![], |ctx, _, _| Ok(camera_angle(ctx.environment.globals.bearing))),
        "zoom" => one(Reads(D::ZOOM), NUMBER, vec![], |ctx, _, _| Ok(Value::Number(ctx.environment.globals.zoom))),
        "heatmap-density" => one(Reads(D::HEATMAP_DENSITY), NUMBER, vec![], |ctx, _, _| {
            Ok(Value::Number(ctx.heatmap_density.filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0)))
        }),
        "elevation" => one(Reads(D::ELEVATION), NUMBER, vec![], |ctx, _, _| {
            Ok(Value::Number(ctx.elevation.filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0)))
        }),
        "line-progress" => one(Reads(D::LINE_PROGRESS), NUMBER, vec![], |ctx, _, _| {
            Ok(Value::Number(ctx.line_progress.filter(|v| *v != 0.0 && !v.is_nan()).unwrap_or(0.0)))
        }),
        "accumulated" => one(Reads(D::ACCUMULATED), VALUE, vec![], |ctx, _, _| Ok(ctx.accumulated.clone().unwrap_or(Value::Null))),
        "+" => va(Pure, NUMBER, NUMBER, |ctx, a, _| {
            let mut r = 0.0;
            for e in a {
                r += e.eval_number(ctx)?;
            }
            Ok(Value::Number(r))
        }),
        "*" => va(Pure, NUMBER, NUMBER, |ctx, a, _| {
            let mut r = 1.0;
            for e in a {
                r *= e.eval_number(ctx)?;
            }
            Ok(Value::Number(r))
        }),
        "-" => Definition {
            ty: NUMBER,
            overloads: vec![
                overload(Pure, Sig::Fixed(vec![NUMBER, NUMBER]), |ctx, a, _| Ok(Value::Number(a[0].eval_number(ctx)? - a[1].eval_number(ctx)?))),
                overload(Pure, Sig::Fixed(vec![NUMBER]), |ctx, a, _| Ok(Value::Number(-a[0].eval_number(ctx)?))),
            ],
        },
        "/" => one(Pure, NUMBER, vec![NUMBER, NUMBER], |ctx, a, _| Ok(Value::Number(a[0].eval_number(ctx)? / a[1].eval_number(ctx)?))),
        "%" => one(Pure, NUMBER, vec![NUMBER, NUMBER], |ctx, a, _| Ok(Value::Number(a[0].eval_number(ctx)? % a[1].eval_number(ctx)?))),
        "ln2" => one(Pure, NUMBER, vec![], |_, _, _| Ok(Value::Number(core::f64::consts::LN_2))),
        "pi" => one(Pure, NUMBER, vec![], |_, _, _| Ok(Value::Number(core::f64::consts::PI))),
        "e" => one(Pure, NUMBER, vec![], |_, _, _| Ok(Value::Number(core::f64::consts::E))),
        "^" => one(Pure, NUMBER, vec![NUMBER, NUMBER], |ctx, a, _| Ok(Value::Number(js_pow(a[0].eval_number(ctx)?, a[1].eval_number(ctx)?)))),
        "min" => va(Pure, NUMBER, NUMBER, |ctx, a, _| {
            let mut r = f64::INFINITY;
            for e in a {
                let v = e.eval_number(ctx)?;
                r = js_min(r, v);
            }
            Ok(Value::Number(r))
        }),
        "max" => va(Pure, NUMBER, NUMBER, |ctx, a, _| {
            let mut r = f64::NEG_INFINITY;
            for e in a {
                let v = e.eval_number(ctx)?;
                r = js_max(r, v);
            }
            Ok(Value::Number(r))
        }),
        "filter-==" => one(Reads(D::FEATURE_PROPERTIES), BOOLEAN, vec![STRING, VALUE], |ctx, a, _| {
            Ok(Value::Bool(legacy_filter_property(ctx, &a[0]).strict_eq(filter_literal(&a[1]))))
        }),
        "filter-id-==" => {
            one(Reads(D::FEATURE_ID), BOOLEAN, vec![VALUE], |ctx, a, _| Ok(Value::Bool(feature_id(ctx).strict_eq(filter_literal(&a[0])))))
        },
        "filter-type-==" => {
            one(Reads(D::GEOMETRY_TYPE), BOOLEAN, vec![STRING], |ctx, a, _| Ok(Value::Bool(geometry_type(ctx).strict_eq(filter_literal(&a[0])))))
        },
        "filter-<" => one(Reads(D::FEATURE_PROPERTIES), BOOLEAN, vec![STRING, VALUE], |ctx, a, _| {
            Ok(Value::Bool(compare_filter_values(&legacy_filter_property(ctx, &a[0]), filter_literal(&a[1]), CmpOp::Lt)))
        }),
        "filter-id-<" => one(Reads(D::FEATURE_ID), BOOLEAN, vec![VALUE], |ctx, a, _| {
            Ok(Value::Bool(compare_filter_values(&feature_id(ctx), filter_literal(&a[0]), CmpOp::Lt)))
        }),
        "filter->" => one(Reads(D::FEATURE_PROPERTIES), BOOLEAN, vec![STRING, VALUE], |ctx, a, _| {
            Ok(Value::Bool(compare_filter_values(&legacy_filter_property(ctx, &a[0]), filter_literal(&a[1]), CmpOp::Gt)))
        }),
        "filter-id->" => one(Reads(D::FEATURE_ID), BOOLEAN, vec![VALUE], |ctx, a, _| {
            Ok(Value::Bool(compare_filter_values(&feature_id(ctx), filter_literal(&a[0]), CmpOp::Gt)))
        }),
        "filter-<=" => one(Reads(D::FEATURE_PROPERTIES), BOOLEAN, vec![STRING, VALUE], |ctx, a, _| {
            Ok(Value::Bool(compare_filter_values(&legacy_filter_property(ctx, &a[0]), filter_literal(&a[1]), CmpOp::Le)))
        }),
        "filter-id-<=" => one(Reads(D::FEATURE_ID), BOOLEAN, vec![VALUE], |ctx, a, _| {
            Ok(Value::Bool(compare_filter_values(&feature_id(ctx), filter_literal(&a[0]), CmpOp::Le)))
        }),
        "filter->=" => one(Reads(D::FEATURE_PROPERTIES), BOOLEAN, vec![STRING, VALUE], |ctx, a, _| {
            Ok(Value::Bool(compare_filter_values(&legacy_filter_property(ctx, &a[0]), filter_literal(&a[1]), CmpOp::Ge)))
        }),
        "filter-id->=" => one(Reads(D::FEATURE_ID), BOOLEAN, vec![VALUE], |ctx, a, _| {
            Ok(Value::Bool(compare_filter_values(&feature_id(ctx), filter_literal(&a[0]), CmpOp::Ge)))
        }),
        "filter-has" => one(Reads(D::FEATURE_PROPERTIES), BOOLEAN, vec![VALUE], |ctx, a, _| Ok(Value::Bool(has_feature_property(ctx, &filter_key(&a[0]))))),
        "filter-has-id" => one(Reads(D::FEATURE_ID), BOOLEAN, vec![], |ctx, _, _| Ok(Value::Bool(!feature_id(ctx).is_null()))),
        "filter-type-in" => one(Reads(D::GEOMETRY_TYPE), BOOLEAN, vec![Type::array(STRING, None)], |ctx, a, _| {
            let t = geometry_type(ctx);
            Ok(Value::Bool(matches!(filter_literal(&a[0]), Value::Array(v) if v.iter().any(|x| x.strict_eq(&t)))))
        }),
        "filter-id-in" => one(Reads(D::FEATURE_ID), BOOLEAN, vec![Type::array(VALUE, None)], |ctx, a, _| {
            let id = feature_id(ctx);
            Ok(Value::Bool(matches!(filter_literal(&a[0]), Value::Array(v) if v.iter().any(|x| x.strict_eq(&id)))))
        }),
        "filter-in-small" | "filter-in-large" => one(Reads(D::FEATURE_PROPERTIES), BOOLEAN, vec![STRING, Type::array(VALUE, None)], |ctx, a, _| {
            let p = legacy_filter_property(ctx, &a[0]);
            Ok(Value::Bool(matches!(filter_literal(&a[1]), Value::Array(v) if v.iter().any(|x| x.strict_eq(&p)))))
        }),
        "all" => Definition {
            ty: BOOLEAN,
            overloads: vec![
                overload(Pure, Sig::Fixed(vec![BOOLEAN, BOOLEAN]), |ctx, a, _| {
                    Ok(Value::Bool(a[0].eval(ctx)?.is_truthy() && a[1].eval(ctx)?.is_truthy()))
                }),
                overload(Pure, Sig::Varargs(BOOLEAN), |ctx, a, _| {
                    for e in a {
                        if !e.eval(ctx)?.is_truthy() {
                            return Ok(Value::Bool(false));
                        }
                    }
                    Ok(Value::Bool(true))
                }),
            ],
        },
        "any" => Definition {
            ty: BOOLEAN,
            overloads: vec![
                overload(Pure, Sig::Fixed(vec![BOOLEAN, BOOLEAN]), |ctx, a, _| {
                    Ok(Value::Bool(a[0].eval(ctx)?.is_truthy() || a[1].eval(ctx)?.is_truthy()))
                }),
                overload(Pure, Sig::Varargs(BOOLEAN), |ctx, a, _| {
                    for e in a {
                        if e.eval(ctx)?.is_truthy() {
                            return Ok(Value::Bool(true));
                        }
                    }
                    Ok(Value::Bool(false))
                }),
            ],
        },
        "!" => one(Pure, BOOLEAN, vec![BOOLEAN], |ctx, a, _| Ok(Value::Bool(!a[0].eval(ctx)?.is_truthy()))),
        "is-supported-script" => one(Reads(D::SUPPORTED_SCRIPT), BOOLEAN, vec![STRING], |ctx, a, _| {
            let Some(check) = ctx.environment().supported_script else { return Ok(Value::Bool(true)) };
            Ok(Value::Bool(check(&a[0].eval_text(ctx)?)))
        }),
        "upcase" => one(Pure, STRING, vec![STRING], |ctx, a, _| Ok(Value::from(a[0].eval_text(ctx)?.to_uppercase()))),
        "downcase" => one(Pure, STRING, vec![STRING], |ctx, a, _| Ok(Value::from(a[0].eval_text(ctx)?.to_lowercase()))),
        "concat" => va(Pure, STRING, VALUE, |ctx, args, key| Ok(Value::from(concat(ctx, args, key)?))),
        "split" => one(Pure, Type::array(STRING, None), vec![STRING, STRING], |ctx, a, key| {
            Ok(Value::Array(match split(ctx, a, key)? {
                Split::Whole(text) => vec![text].into(),
                Split::Parts(parts) => parts.into(),
            }))
        }),
        "join" => one(Pure, STRING, vec![Type::array(STRING, None), STRING], |ctx, a, key| {
            let too_long = || built_too_long("join", key);
            let values = match split_call(&a[0]) {
                Some((operands, split_key)) => match split(ctx, operands, split_key)? {
                    // Joining a single part returns it, whatever the delimiter.
                    Split::Whole(text) => {
                        a[1].eval_text(ctx)?;
                        return if text.as_str().is_some_and(|s| s.len() <= MAX_BUILT_STRING) { Ok(text) } else { Err(too_long()) };
                    }
                    Split::Parts(parts) => parts.into(),
                },
                None => match a[0].eval(ctx)? {
                    Value::Array(values) => values,
                    _ => {
                        a[1].eval_text(ctx)?;
                        return Ok(Value::from(""));
                    }
                },
            };
            let delim = a[1].eval_text(ctx)?;
            if let [text @ Value::String(s)] = &*values
                && s.len() <= MAX_BUILT_STRING
            {
                return Ok(text.clone());
            }
            Value::try_join_text(&values, &delim, MAX_BUILT_STRING).map(Value::from).ok_or_else(too_long)
        }),
        "resolved-locale" => one(Pure, STRING, vec![COLLATOR], |ctx, a, _| match a[0].eval(ctx)? {
            Value::Collator(c) => Ok(Value::from(c.resolved_locale())),
            _ => Ok(Value::Null),
        }),
    }.or_else(|| Unary::definition(name))
}

#[cfg(feature = "archive")]
variants!(Unary {
    0 => Neg, 1 => Abs, 2 => Sqrt, 3 => Floor, 4 => Ceil, 5 => Round, 6 => Ln, 7 => Log2, 8 => Log10, 9 => Sin, 10 => Cos, 11 => Tan, 12 => Asin, 13 => Acos, 14 => Atan,
});
