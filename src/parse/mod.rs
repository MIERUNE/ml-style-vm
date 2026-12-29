//! Build the expression tree and apply annotations from the expected Style Spec type.

use crate::math;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec::Vec;
mod bindings;
mod branches;
mod curves;
mod formatting;

use super::compound::{self, Sig};
use super::expr::*;
use super::geometry;
use super::types::{Type, check_subtype};
use super::value::Value;
use alloc::sync::Arc;
use bindings::Scope;
use core::cell::RefCell;
use core::fmt::Write;
use serde_json::Value as J;

/// A compilation error in an expression or global state declaration.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct ParseError {
    /// Location relative to the input, such as `[2][0]`. Empty for the root.
    pub path: String,
    /// Explanation of the error at this location.
    pub message: String,
}

pub(crate) const NUMBER_RANGE: &str = "Number exceeds the finite range of a double-precision value.";

// Only walk literal data here. Operators such as match validate their own
// numeric arguments and report errors at the corresponding argument.
pub(crate) fn check_literal(input: &J) -> Result<(), ParseError> {
    fn visit(value: &J, remaining: usize) -> Result<(), ParseError> {
        match value {
            J::Number(n) if n.as_f64().is_none() => {
                return Err(ParseError { path: String::new(), message: NUMBER_RANGE.into() });
            }
            J::Array(_) | J::Object(_) if remaining == 0 => {
                return Err(ParseError { path: String::new(), message: "Literal exceeds the nesting limit.".into() });
            }
            J::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    visit(item, remaining - 1).map_err(|mut e| {
                        e.path.insert_str(0, &format!("[{i}]"));
                        e
                    })?;
                }
            }
            J::Object(entries) => {
                for (key, item) in entries {
                    visit(item, remaining - 1).map_err(|mut e| {
                        e.path.insert_str(0, &format!("[{key:?}]"));
                        e
                    })?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    visit(input, crate::MAX_JSON_DEPTH)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Annotation {
    Assert,
    Coerce,
    Omit,
}

pub struct ParseCtx<'a> {
    // Borrow the parse stack. Only errors and nodes that report runtime errors need a path.
    parent: Option<(&'a ParseCtx<'a>, usize)>,
    scope: Option<&'a Scope<'a>>,
    errors: &'a RefCell<Vec<ParseError>>,
    pub expected: Option<Type>,
}

pub fn is_expression_name(name: &str) -> bool {
    matches!(
        name,
        "array"
            | "at"
            | "boolean"
            | "case"
            | "coalesce"
            | "collator"
            | "format"
            | "image"
            | "in"
            | "index-of"
            | "interpolate"
            | "interpolate-hcl"
            | "interpolate-lab"
            | "interpolate-oklab"
            | "interpolate-oklch"
            | "length"
            | "let"
            | "literal"
            | "match"
            | "number"
            | "number-format"
            | "object"
            | "semiliteral"
            | "slice"
            | "step"
            | "string"
            | "to-boolean"
            | "to-color"
            | "to-number"
            | "to-string"
            | "var"
            | "within"
            | "distance"
            | "global-state"
    ) || CmpOp::parse(name).is_some()
        || compound::definition(name).is_some()
}

fn js_typeof(v: &J) -> &'static str {
    match v {
        J::Null | J::Array(_) | J::Object(_) => "object",
        J::Bool(_) => "boolean",
        J::Number(_) => "number",
        J::String(_) => "string",
    }
}

impl ParseCtx<'_> {
    pub fn new(expected: Option<Type>, errors: &RefCell<Vec<ParseError>>) -> ParseCtx<'_> {
        ParseCtx { parent: None, scope: None, errors, expected }
    }

    fn argument_path(&self) -> String {
        fn append(ctx: &ParseCtx, key: &mut String) {
            if let Some((parent, i)) = ctx.parent {
                append(parent, key);
                write!(key, "[{i}]").unwrap();
            }
        }
        let mut key = String::new();
        append(self, &mut key);
        key
    }

    fn child(&self, index: usize, expected: Option<Type>) -> ParseCtx<'_> {
        ParseCtx { parent: Some((self, index)), scope: self.scope, errors: self.errors, expected }
    }

    #[cold]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn record_error(&self, message: impl Into<String>, keys: &[usize]) {
        let mut key = self.argument_path();
        for k in keys {
            write!(key, "[{k}]").unwrap();
        }
        self.errors.borrow_mut().push(ParseError { path: key, message: message.into() });
    }

    fn fail<T>(&self, message: impl Into<String>, keys: &[usize]) -> Option<T> {
        self.record_error(message, keys);
        None
    }

    fn require_subtype(&self, expected: &Type, actual: &Type) -> Option<()> {
        if let Some(message) = check_subtype(expected, actual) {
            return self.fail(message, &[]);
        }
        Some(())
    }

    fn parse_at(&self, expr: &J, index: usize, expected: Option<Type>) -> Option<Expr> {
        self.child(index, expected).parse_expression(expr, None)
    }

    fn literal_value(&self, input: &J) -> Option<Value> {
        if let Err(mut error) = check_literal(input) {
            error.path.insert_str(0, &self.argument_path());
            self.errors.borrow_mut().push(error);
            return None;
        }
        Some(Value::from_json(input))
    }

    pub fn parse_expression(&self, expr: &J, ann: Option<Annotation>) -> Option<Expr> {
        let mut parsed = match expr {
            J::Number(n) => {
                let Some(n) = n.as_f64() else { return self.fail(NUMBER_RANGE, &[]) };
                Expr::literal(Type::Number, Value::Number(n))
            }
            J::Null | J::Bool(_) | J::String(_) => {
                let value = Value::from_json(expr);
                Expr::literal(value.type_of(), value)
            }
            J::Array(args) => {
                if args.is_empty() {
                    return self.fail("Expected an array with at least one element. If you wanted a literal array, use [\"literal\", []].", &[]);
                }
                let Some(op) = args[0].as_str() else {
                    return self.fail(
                        format!(
                            "Expression name must be a string, but found {} instead. If you wanted a literal array, use [\"literal\", [...]].",
                            js_typeof(&args[0])
                        ),
                        &[0],
                    );
                };
                self.parse_form(op, args)?
            }
            J::Object(_) => return self.fail("Bare objects invalid. Use [\"literal\", {...}] instead.", &[]),
        };
        if let Some(expected) = &self.expected {
            if let Some(default) = implicit_annotation(expected, &parsed.ty) {
                let annotation = ann.unwrap_or(default);
                if annotation != Annotation::Omit {
                    parsed = annotate(parsed, expected, annotation, self.argument_path());
                }
            } else {
                self.require_subtype(expected, &parsed.ty)?;
            }
        }
        if !matches!(parsed.node, Node::Literal(_))
            && parsed.ty != Type::ResolvedImage
            && can_fold_at_parse_time(&parsed)
        {
            match parsed.evaluate(&EvalContext {
                environment: crate::Environment::new(Globals { zoom: f64::NAN, ..Default::default() }),
                ..Default::default()
            }) {
                Ok(v) => parsed = Expr::literal(parsed.ty, v),
                Err(e) => return self.fail(e.message, &[]),
            }
        }
        Some(parsed)
    }

    fn parse_form(&self, op: &str, args: &[J]) -> Option<Expr> {
        match op {
            "literal" => self.parse_literal(args),
            "array" | "boolean" | "number" | "object" | "string" => self.parse_assertion(op, args),
            "to-boolean" | "to-color" | "to-number" | "to-string" => self.parse_coercion(op, args),
            "at" => self.parse_array_index(args),
            "case" => self.parse_case(args),
            "coalesce" => self.parse_coalesce(args),
            "collator" => self.parse_collator(args),
            "format" => self.parse_format(args),
            "image" => self.parse_image(args),
            "in" | "index-of" => self.parse_sequence_search(op, args),
            "step" | "interpolate" | "interpolate-hcl" | "interpolate-lab" | "interpolate-oklch"
            | "interpolate-oklab" => self.parse_stop_expression(op, args),
            "length" => self.parse_length(args),
            "let" => self.parse_let(args),
            "match" => self.parse_match(args),
            "number-format" => self.parse_number_format(args),
            "semiliteral" => self.parse_semiliteral(args),
            "slice" => self.parse_slice(args),
            "var" => self.parse_var(args),
            "within" => self.parse_within(args),
            "distance" => self.parse_distance(args),
            "global-state" => self.parse_global_state(args),
            _ => match CmpOp::parse(op) {
                Some(cmp) => self.parse_comparison(cmp, args),
                None => self.parse_compound(op, args),
            },
        }
    }

    fn parse_literal(&self, args: &[J]) -> Option<Expr> {
        if args.len() != 2 {
            return self.fail(
                format!("'literal' expression requires exactly one argument, but found {} instead.", args.len() - 1),
                &[],
            );
        }
        let v = self.child(1, None).literal_value(&args[1])?;
        let mut ty = v.type_of();
        if let (Type::Array(_, Some(0)), Some(Type::Array(_, n))) = (&ty, &self.expected)
            && (n.is_none() || *n == Some(0))
        {
            ty = self.expected.clone().unwrap();
        }
        Some(Expr::literal(ty, v))
    }

    fn parse_semiliteral(&self, args: &[J]) -> Option<Expr> {
        if args.len() != 2 {
            return self.fail(
                format!(
                    "'semiliteral' expression requires exactly one argument, but found {} instead.",
                    args.len() - 1
                ),
                &[],
            );
        }
        let J::Array(items) = &args[1] else {
            let v = self.child(1, None).literal_value(&args[1])?;
            return Some(Expr::literal(v.type_of(), v));
        };
        let ctx = self.child(1, None);
        let mut parsed = Vec::with_capacity(items.len());
        for (i, item) in items.iter().enumerate() {
            parsed.push(ctx.parse_at(item, i, Some(Type::Value))?);
        }
        let mut el: Option<Type> = None;
        for e in &parsed {
            match &el {
                None => el = Some(e.ty.clone()),
                Some(t) if t.is_identical_to(&e.ty) => {}
                Some(_) => {
                    el = Some(Type::Value);
                    break;
                }
            }
        }
        Some(Expr { ty: Type::array(el.unwrap_or(Type::Value), Some(parsed.len())), node: Node::Semiliteral(parsed) })
    }

    fn parse_assertion(&self, name: &str, args: &[J]) -> Option<Expr> {
        let operands = &args[1..];
        let (ty, candidates) = match (name, operands) {
            (_, []) => return self.fail("Expected at least one argument.", &[]),
            ("array", [_]) => (Type::array(Type::Value, None), operands),
            ("array", [item, rest @ ..]) => {
                let item = match item.as_str() {
                    Some("string") => Type::String,
                    Some("number") => Type::Number,
                    Some("boolean") => Type::Boolean,
                    _ => {
                        return self
                            .fail(r#"The item type argument of "array" must be one of string, number, boolean"#, &[1]);
                    }
                };
                // A single remaining operand is always the value being tested.
                let (length, values) = match rest {
                    [_] => (None, rest),
                    [J::Null, values @ ..] => (None, values),
                    [length, values @ ..] => {
                        let Some(n) = length.as_f64().filter(|n| *n >= 0.0 && math::fract(*n) == 0.0) else {
                            return self
                                .fail(r#"The length argument to "array" must be a positive integer literal"#, &[2]);
                        };
                        (Some(n as usize), values)
                    }
                    [] => unreachable!("array item type requires a value"),
                };
                (Type::array(item, length), values)
            }
            ("object", _) => (Type::Object, operands),
            ("number", _) => (Type::Number, operands),
            ("boolean", _) => (Type::Boolean, operands),
            ("string", _) => (Type::String, operands),
            _ => unreachable!("unknown assertion operator"),
        };
        let first = args.len() - candidates.len();
        let mut parsed = Vec::with_capacity(candidates.len());
        for (offset, value) in candidates.iter().enumerate() {
            parsed.push(self.parse_at(value, first + offset, Some(Type::Value))?);
        }
        Some(Expr { ty, node: Node::Assertion { args: parsed, key: self.argument_path() } })
    }

    fn parse_coercion(&self, name: &str, args: &[J]) -> Option<Expr> {
        if args.len() < 2 {
            return self.fail("Expected at least one argument.", &[]);
        }
        if (name == "to-boolean" || name == "to-string") && args.len() != 2 {
            return self.fail("Expected one argument.", &[]);
        }
        let ty = match name {
            "to-boolean" => Type::Boolean,
            "to-color" => Type::Color,
            "to-number" => Type::Number,
            _ => Type::String,
        };
        let mut parsed = Vec::with_capacity(args.len() - 1);
        for (i, a) in args.iter().enumerate().skip(1) {
            parsed.push(self.parse_at(a, i, Some(Type::Value))?);
        }
        Some(Expr { ty, node: Node::Coercion { args: parsed, key: self.argument_path() } })
    }

    fn parse_comparison(&self, op: CmpOp, args: &[J]) -> Option<Expr> {
        if args.len() != 3 && args.len() != 4 {
            return self.fail("Expected two or three arguments.", &[]);
        }
        let comparable = |t: &Type| match op {
            CmpOp::Eq | CmpOp::Ne => {
                matches!(t, Type::Boolean | Type::String | Type::Number | Type::Null | Type::Value)
            }
            _ => matches!(t, Type::String | Type::Number | Type::Value),
        };
        let mut lhs = self.parse_at(&args[1], 1, Some(Type::Value))?;
        if !comparable(&lhs.ty) {
            return self
                .child(1, None)
                .fail(format!("\"{}\" comparisons are not supported for type '{}'.", op.name(), lhs.ty), &[]);
        }
        let mut rhs = self.parse_at(&args[2], 2, Some(Type::Value))?;
        if !comparable(&rhs.ty) {
            return self
                .child(2, None)
                .fail(format!("\"{}\" comparisons are not supported for type '{}'.", op.name(), rhs.ty), &[]);
        }
        if lhs.ty.kind() != rhs.ty.kind() && lhs.ty != Type::Value && rhs.ty != Type::Value {
            return self.fail(format!("Cannot compare types '{}' and '{}'.", lhs.ty, rhs.ty), &[]);
        }
        if op.is_order() {
            if lhs.ty == Type::Value && rhs.ty != Type::Value {
                lhs = Expr { ty: rhs.ty.clone(), node: Node::Assertion { args: vec![lhs], key: self.argument_path() } };
            } else if lhs.ty != Type::Value && rhs.ty == Type::Value {
                rhs = Expr { ty: lhs.ty.clone(), node: Node::Assertion { args: vec![rhs], key: self.argument_path() } };
            }
        }
        let mut collator = None;
        if args.len() == 4 {
            let s = |t: &Type| matches!(t, Type::String | Type::Value);
            if !s(&lhs.ty) && !s(&rhs.ty) {
                return self.fail("Cannot use collator to compare non-string types.", &[]);
            }
            collator = Some(Box::new(self.parse_at(&args[3], 3, Some(Type::Collator))?));
        }
        Some(Expr {
            ty: Type::Boolean,
            node: Node::Comparison { op, lhs: Box::new(lhs), rhs: Box::new(rhs), collator, key: self.argument_path() },
        })
    }

    fn parse_array_index(&self, args: &[J]) -> Option<Expr> {
        if args.len() != 3 {
            return self.fail(format!("Expected 2 arguments, but found {} instead.", args.len() - 1), &[]);
        }
        let index = self.parse_at(&args[1], 1, Some(Type::Number));
        let input = self.parse_at(&args[2], 2, Some(Type::array(self.expected.clone().unwrap_or(Type::Value), None)));
        let (index, input) = (index?, input?);
        let Type::Array(item, _) = &input.ty else { return None };
        Some(Expr {
            ty: (**item).clone(),
            node: Node::At { index: Box::new(index), input: Box::new(input), key: self.argument_path() },
        })
    }

    fn parse_sequence_search(&self, op: &str, args: &[J]) -> Option<Expr> {
        let is_index_of = op == "index-of";
        if is_index_of {
            if args.len() <= 2 || args.len() >= 5 {
                return self.fail(format!("Expected 2 or 3 arguments, but found {} instead.", args.len() - 1), &[]);
            }
        } else if args.len() != 3 {
            return self.fail(format!("Expected 2 arguments, but found {} instead.", args.len() - 1), &[]);
        }
        let needle = self.parse_at(&args[1], 1, Some(Type::Value));
        let haystack = self.parse_at(&args[2], 2, Some(Type::Value));
        let (needle, haystack) = (needle?, haystack?);
        if !matches!(needle.ty, Type::Boolean | Type::String | Type::Number | Type::Null | Type::Value) {
            return self.fail(
                format!(
                    "Expected first argument to be of type boolean, string, number or null, but found {} instead",
                    needle.ty
                ),
                &[],
            );
        }
        let key = self.argument_path();
        if !is_index_of {
            let index = LiteralIndex::build(&haystack);
            return Some(Expr {
                ty: Type::Boolean,
                node: Node::In { needle: Box::new(needle), haystack: Box::new(haystack), index, key },
            });
        }
        let from = if args.len() == 4 { Some(Box::new(self.parse_at(&args[3], 3, Some(Type::Number))?)) } else { None };
        let index = LiteralIndex::for_index_of(&haystack, from.as_deref());
        Some(Expr {
            ty: Type::Number,
            node: Node::IndexOf { needle: Box::new(needle), haystack: Box::new(haystack), from, index, key },
        })
    }

    fn parse_slice(&self, args: &[J]) -> Option<Expr> {
        if args.len() <= 2 || args.len() >= 5 {
            return self.fail(format!("Expected 2 or 3 arguments, but found {} instead.", args.len() - 1), &[]);
        }
        let input = self.parse_at(&args[1], 1, Some(Type::Value));
        let begin = self.parse_at(&args[2], 2, Some(Type::Number));
        let (input, begin) = (input?, begin?);
        if !matches!(input.ty, Type::Array(..) | Type::String | Type::Value) {
            return self.fail(
                format!("Expected first argument to be of type array or string, but found {} instead", input.ty),
                &[],
            );
        }
        let end = if args.len() == 4 { Some(Box::new(self.parse_at(&args[3], 3, Some(Type::Number))?)) } else { None };
        Some(Expr {
            ty: input.ty.clone(),
            node: Node::Slice { input: Box::new(input), begin: Box::new(begin), end, key: self.argument_path() },
        })
    }

    fn parse_length(&self, args: &[J]) -> Option<Expr> {
        if args.len() != 2 {
            return self.fail(format!("Expected 1 argument, but found {} instead.", args.len() - 1), &[]);
        }
        let input = self.parse_at(&args[1], 1, None)?;
        if !matches!(input.ty, Type::Array(..) | Type::String | Type::Value) {
            return self
                .fail(format!("Expected argument of type string or array, but found {} instead.", input.ty), &[]);
        }
        Some(Expr { ty: Type::Number, node: Node::Length { input: Box::new(input), key: self.argument_path() } })
    }

    fn output_type(&self) -> Option<Type> {
        self.expected.clone().filter(|t| *t != Type::Value)
    }

    fn parse_global_state(&self, args: &[J]) -> Option<Expr> {
        if args.len() != 2 {
            return self.fail(format!("Expected 1 argument, but found {} instead.", args.len() - 1), &[]);
        }
        match &args[1] {
            J::Null => self.fail("Global state property must be defined.", &[]),
            J::String(s) => Some(Expr { ty: Type::Value, node: Node::GlobalState(s.clone()) }),
            v => self.fail(format!("Global state property must be string, but found {} instead.", js_typeof(v)), &[]),
        }
    }

    fn parse_within(&self, args: &[J]) -> Option<Expr> {
        if args.len() != 2 {
            return self.fail(
                format!("'within' expression requires exactly one argument, but found {} instead.", args.len() - 1),
                &[],
            );
        }
        match geometry::Within::parse(&args[1]) {
            Some(p) => Some(Expr {
                ty: Type::Boolean,
                node: Node::Within { target: crate::spatial::WithinTarget(Arc::new(p)) },
            }),
            None => {
                self.fail("'within' expression requires valid geojson object that contains polygon geometry type.", &[])
            }
        }
    }

    fn parse_distance(&self, args: &[J]) -> Option<Expr> {
        if args.len() != 2 {
            return self.fail(
                format!("'distance' expression requires exactly one argument, but found {} instead.", args.len() - 1),
                &[],
            );
        }
        match geometry::distance_geometries(&args[1]) {
            Some(g) => Some(Expr {
                ty: Type::Number,
                node: Node::Distance { target: crate::spatial::DistanceTarget(Arc::new(g)), key: self.argument_path() },
            }),
            None => self
                .fail("'distance' expression requires valid geojson object that contains polygon geometry type.", &[]),
        }
    }

    fn parse_compound(&self, op: &str, args: &[J]) -> Option<Expr> {
        let Some((name, definition)) = compound::definition(op) else {
            return self.fail(
                format!("Unknown expression \"{op}\". If you wanted a literal array, use [\"literal\", [...]]."),
                &[0],
            );
        };
        let operands = &args[1..];
        let candidates = definition.overloads.iter().filter(|o| o.signature.accepts_arity(operands.len()));
        let mut choices = candidates.clone().peekable();
        let build = |args: Vec<Expr>, overload: &compound::Overload| {
            let evaluator = compound::Evaluator::prepare(op, &args, overload.call, || self.argument_path());
            Expr {
                ty: definition.ty.clone(),
                node: Node::Compound {
                    name,
                    evaluation: overload.evaluation,
                    evaluator,
                    args: args.into_boxed_slice(),
                },
            }
        };
        let checkpoint = self.errors.borrow().len();
        if let Some(first) = choices.next() {
            if choices.peek().is_none() {
                // A single matching arity owns its diagnostics.
                let operands = self.parse_operands(operands, &first.signature, checkpoint)?;
                return Some(build(operands, first));
            }
            for overload in core::iter::once(first).chain(choices) {
                if let Some(operands) = self.parse_operands(operands, &overload.signature, checkpoint) {
                    return Some(build(operands, overload));
                }
                self.errors.borrow_mut().truncate(checkpoint);
            }
        }

        // No candidate accepted the inputs. Re-read them without annotations
        // to report their actual types, including any syntax errors.
        let mut signatures = candidates.map(|o| o.signature.to_string()).collect::<Vec<_>>();
        if signatures.is_empty() {
            signatures = definition.overloads.iter().map(|o| o.signature.to_string()).collect();
        }
        let mut types = Vec::with_capacity(operands.len());
        for (i, operand) in operands.iter().enumerate() {
            types.push(self.parse_at(operand, i + 1, None)?.ty.to_string());
        }
        self.fail(
            format!("Expected arguments of type {}, but found ({}) instead.", signatures.join(" | "), types.join(", ")),
            &[],
        )
    }

    fn parse_operands(&self, operands: &[J], signature: &Sig, checkpoint: usize) -> Option<Vec<Expr>> {
        let mut expressions = Vec::with_capacity(operands.len());
        for (i, operand) in operands.iter().enumerate() {
            expressions.push(self.parse_at(operand, i + 1, Some(signature.parameter(i).clone()))?);
        }
        // parse_at checks or annotates each result against its parameter.
        (self.errors.borrow().len() == checkpoint).then_some(expressions)
    }
}

fn implicit_annotation(expected: &Type, actual: &Type) -> Option<Annotation> {
    use Type::*;
    let annotation = match (expected, actual) {
        (String | Number | Boolean | Object | Array(..), Value) => Annotation::Assert,
        (ProjectionDefinition | ColorArray, String | Array(..) | Value)
        | (Color | Formatted | ResolvedImage, String | Value)
        | (Padding | NumberArray, Number | Array(..) | Value)
        | (VariableAnchorOffsetCollection, Array(..) | Value) => Annotation::Coerce,
        _ => return None,
    };
    Some(annotation)
}

fn annotate(parsed: Expr, ty: &Type, ann: Annotation, key: String) -> Expr {
    match ann {
        Annotation::Assert => Expr { ty: ty.clone(), node: Node::Assertion { args: vec![parsed], key } },
        Annotation::Coerce => Expr { ty: ty.clone(), node: Node::Coercion { args: vec![parsed], key } },
        Annotation::Omit => parsed,
    }
}

fn can_fold_at_parse_time(e: &Expr) -> bool {
    let foldable = match &e.node {
        Node::Var { bound, .. } => return can_fold_at_parse_time(bound),
        Node::Compound { evaluation, .. } => matches!(evaluation, compound::Evaluation::Pure),
        Node::Collator { .. } | Node::FixedCollator(_) => false,
        _ => crate::Dependencies::direct(e).is_empty(),
    };
    let annotation = matches!(e.node, Node::Coercion { .. } | Node::Assertion { .. });
    foldable
        && e.try_each_child(|child| {
            let constant =
                if annotation { can_fold_at_parse_time(child) } else { matches!(child.node, Node::Literal(_)) };
            constant.then_some(())
        })
        .is_some()
}
