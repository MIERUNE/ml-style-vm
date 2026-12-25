//! Labels and image names built from feature properties. Unsupported formatting and inputs
//! with special coercion rules fall back to the tree.
use super::{CmpOp, EvalContext, Expr, Node, Object, Program, Type, Value};
use crate::value::{Formatted, ResolvedImage};
use crate::{MAX_BUILT_STRING, Properties, PropertyRef};
use alloc::boxed::Box;
use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
pub(super) mod sections;
use sections::Section;

#[derive(Debug)]
pub(crate) enum Label {
    Single(Single),
    Sections(Vec<Section>),
    Select { tests: Vec<CaseTest>, children: Vec<Label> },
    Image(NameExpr),
    ImageCoalesce(Vec<Label>),
    Null,
}

#[derive(Debug)]
pub(crate) enum CaseTest {
    Ast,
    Compiled(Arc<Program>),
    NameEq(Box<NameExpr>, Arc<str>),
}

#[derive(Debug)]
pub(crate) enum NameExpr {
    Literal(Arc<str>),
    Property(Arc<str>),
    AssertedString(Arc<str>),
    Global(Arc<str>),
    Number(Arc<Program>),
    Compiled(Arc<Program>),
    Concat(Vec<NameExpr>),
    Select { tests: Vec<CaseTest>, children: Vec<NameExpr> },
}

fn push_bounded(out: &mut String, s: &str) -> Option<()> {
    if s.len() > MAX_BUILT_STRING - out.len() {
        return None;
    }
    out.push_str(s);
    Some(())
}

impl NameExpr {
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn compile(arg: &Expr, state: Option<&Arc<Object>>, depth: usize) -> Option<Self> {
        if depth > 16 {
            return None;
        }
        let arg = unwrap_single_use(arg);
        if arg.ty == Type::ResolvedImage {
            return None;
        }
        match &arg.node {
            Node::Literal(Value::String(s)) => Some(Self::Literal(s.clone())),
            Node::GlobalState(key) => Some(Self::Global(Arc::from(key.as_str()))),
            Node::Compound { name: "concat", args, .. } => {
                let mut parts = Vec::with_capacity(args.len());
                for a in args {
                    parts.push(Self::compile(a, state, depth + 1)?);
                }
                Some(Self::Concat(parts))
            }
            Node::Assertion { args, .. } if arg.ty == Type::String && args.len() == 1 => {
                let inner = unwrap_single_use(&args[0]);
                if inner.ty == Type::String {
                    return Self::compile(inner, state, depth + 1);
                }
                property(inner, "get").map(Self::AssertedString)
            }
            Node::Coercion { args, .. } if arg.ty == Type::String && args.len() == 1 => {
                let inner = unwrap_single_use(&args[0]);
                if inner.ty == Type::String {
                    return Self::compile(inner, state, depth + 1);
                }
                if inner.ty == Type::Number {
                    let prog = Program::build(inner, state)?;
                    return (prog.kind == super::Number && !prog.inputs.reads_supported_script())
                        .then_some(Self::Number(prog));
                }
                if let Some(k) = property(inner, "get") {
                    return Some(Self::Property(k));
                }
                None
            }
            Node::Match { input, outputs, otherwise, .. } if is_supported_match_input(input) => {
                let mut children = Vec::with_capacity(outputs.len() + 1);
                for arm in outputs {
                    children.push(Self::compile(arm, state, depth + 1)?);
                }
                children.push(Self::compile(otherwise, state, depth + 1)?);
                Some(Self::Select { tests: Vec::new(), children })
            }
            Node::Step { input, outputs, .. } if input.compound_name() == Some("zoom") => {
                let mut children = Vec::with_capacity(outputs.len());
                for arm in outputs {
                    children.push(Self::compile(arm, state, depth + 1)?);
                }
                Some(Self::Select { tests: Vec::new(), children })
            }
            Node::Case { branches, otherwise } => {
                if let Some(tests) = compile_case_tests(branches, state, depth + 1) {
                    let mut children = Vec::with_capacity(branches.len() + 1);
                    let mut ok = true;
                    for (_, arm) in branches {
                        match Self::compile(arm, state, depth + 1) {
                            Some(c) => children.push(c),
                            None => {
                                ok = false;
                                break;
                            }
                        }
                    }
                    if ok && let Some(fb) = Self::compile(otherwise, state, depth + 1) {
                        children.push(fb);
                        return Some(Self::Select { tests, children });
                    }
                }
                if arg.ty == Type::String
                    && let Some(prog) = Program::build(arg, state)
                    && prog.kind == super::Choice
                    && !prog.inputs.reads_supported_script()
                {
                    return Some(Self::Compiled(prog));
                }
                None
            }
            _ => {
                if let Some(k) = property(arg, "get") {
                    return Some(Self::Property(k));
                }
                if arg.ty == Type::String
                    && let Some(prog) = Program::build(arg, state)
                    && prog.kind == super::Choice
                    && !prog.inputs.reads_supported_script()
                {
                    return Some(Self::Compiled(prog));
                }
                None
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn append(&self, mut e: &Expr, ctx: &EvalContext, defaults: Option<&Object>, out: &mut String) -> Option<()> {
        match self {
            Self::Literal(s) => push_bounded(out, s),
            Self::Property(key) => {
                let value = ctx.properties()?.get(key).unwrap_or(PropertyRef::Null);
                value.try_append_text(out, MAX_BUILT_STRING)
            }
            Self::AssertedString(key) => {
                let s = ctx.properties()?.get(key)?.as_str()?;
                push_bounded(out, s)
            }
            Self::Global(key) => {
                let globals = ctx.globals();
                let value = PropertyRef::from(globals.lookup_state(key, globals.state_defaults.as_deref()));
                value.try_append_text(out, MAX_BUILT_STRING)
            }
            Self::Number(prog) => {
                let s = crate::value::js_number_to_string(prog.eval_number(ctx, defaults)?);
                push_bounded(out, &s)
            }
            Self::Compiled(prog) => push_bounded(out, &prog.eval_string(ctx, defaults)?),
            Self::Concat(parts) => {
                e = unwrap_name_expr(e);
                let Node::Compound { name: "concat", args, .. } = &e.node else { return None };
                if parts.len() != args.len() {
                    return None;
                }
                for (part, arg) in parts.iter().zip(args) {
                    part.append(arg, ctx, defaults, out)?;
                }
                Some(())
            }
            Self::Select { tests, children } => {
                let (index, child) = select_branch(unwrap_name_expr(e), tests, ctx, defaults)?;
                children.get(index)?.append(child, ctx, defaults, out)
            }
        }
    }

    fn build_name(&self, e: &Expr, ctx: &EvalContext, defaults: Option<&Object>) -> Option<String> {
        let mut name = String::new();
        self.append(e, ctx, defaults, &mut name)?;
        Some(name)
    }

    fn resolve(&self, e: &Expr, ctx: &EvalContext, defaults: Option<&Object>) -> Option<Value> {
        let name = self.build_name(e, ctx, defaults)?;
        // The host can observe this lookup. All fallible work must precede it.
        Some(ctx.resolve_image(name))
    }
}

fn unwrap_name_expr(mut e: &Expr) -> &Expr {
    loop {
        e = unwrap_single_use(e);
        match &e.node {
            Node::Assertion { args, .. } | Node::Coercion { args, .. } if e.ty == Type::String && args.len() == 1 => {
                e = &args[0];
            }
            _ => return e,
        }
    }
}

fn select_branch<'a>(
    cur: &'a Expr,
    tests: &[CaseTest],
    ctx: &EvalContext,
    defaults: Option<&Object>,
) -> Option<(usize, &'a Expr)> {
    match &cur.node {
        Node::Match { input, cases, outputs, otherwise } => {
            let value = eval_match_input(input, ctx)?;
            let i = value.and_then(|v| cases.find(v)).unwrap_or(outputs.len());
            Some((i, outputs.get(i).unwrap_or(otherwise)))
        }
        Node::Step { labels, outputs, .. } => {
            let zoom = ctx.globals().zoom;
            if zoom.is_nan() {
                return None;
            }
            let i = labels.partition_point(|&stop| stop <= zoom).saturating_sub(1);
            Some((i, outputs.get(i)?))
        }
        Node::Case { branches, otherwise } => {
            for (i, (test, arm)) in branches.iter().enumerate() {
                let matched = match tests.get(i) {
                    Some(CaseTest::Compiled(prog)) => prog.eval_bool(ctx, defaults)?,
                    Some(CaseTest::NameEq(name_expr, expected)) => {
                        let Node::Comparison { op: CmpOp::Eq, lhs, rhs, collator: None, .. } =
                            &unwrap_single_use(test).node
                        else {
                            return None;
                        };
                        let side = if literal_string(rhs).is_some() { lhs } else { rhs };
                        name_expr.build_name(side, ctx, defaults)?.as_str() == expected.as_ref()
                    }
                    _ => eval_simple_case_test(test, ctx)?,
                };
                if matched {
                    return Some((i, arm));
                }
            }
            Some((branches.len(), otherwise.as_ref()))
        }
        _ => None,
    }
}

#[derive(Debug)]
pub(crate) struct Single {
    branches: Vec<(Arc<str>, Text)>,
    otherwise: Text,
    // Non-empty delimiters from outer join(split(...)) normalizers. When none
    // match, the text passes through unchanged; matching text falls back to tree.
    delims: Vec<Arc<str>>,
    empty: Arc<Formatted>,
}

#[derive(Debug, PartialEq, Eq)]
enum Text {
    Literal(Arc<str>),
    Property(Arc<str>),
    StringProperty(Arc<str>),
    First(Vec<Arc<str>>, Option<Arc<str>>, bool),
    Conditional(Box<ConditionalKeys>),
    Concat(Vec<Part>),
}

/// Two ordered property lists selected by one shared string comparison.
#[derive(Debug, PartialEq, Eq)]
struct ConditionalKeys {
    key: Arc<str>,
    expected: Arc<str>,
    yes: Vec<Arc<str>>,
    no: Vec<Arc<str>>,
}

fn unwrap_single_use(mut e: &Expr) -> &Expr {
    loop {
        match &e.node {
            Node::Let { bindings, result } if matches!(bindings.as_slice(), [b] if !b.referenced) => e = result,
            Node::Var { bound, .. } => e = bound,
            _ => return e,
        }
    }
}

fn normalized_text(mut e: &Expr, delims: &mut Vec<Arc<str>>) -> Option<Text> {
    // Bindings are lazy. A split shared across match arms is read only on the
    // selected path. Don't inline arbitrary shared subtrees into Text.
    let has_bindings = matches!(e.node, Node::Let { .. });
    while let Node::Let { bindings, result } = &e.node {
        if bindings.iter().any(|b| b.referenced && crate::compound::split_call(&b.expression).is_none()) {
            return None;
        }
        e = result;
    }
    let Node::Coercion { args, .. } = &e.node else { return None };
    let [inner] = args.as_slice() else { return None };
    e = unwrap_single_use(inner);
    while let Node::Compound { name: "join", args, .. } = &e.node {
        let [split_expr, sep_expr] = args.as_ref() else { return None };
        literal_string(sep_expr)?;
        let (split_args, _) = crate::compound::split_call(unwrap_single_use(split_expr))?;
        let [text_expr, delim_expr] = split_args else { return None };
        let from = literal_string(delim_expr)?;
        if from.is_empty() || delims.len() >= 8 {
            return None;
        }
        delims.push(from.clone());
        e = unwrap_single_use(text_expr);
        if let Node::Match { input, cases, outputs, otherwise } = &e.node {
            let Node::Literal(value) = &input.node else { return None };
            e = unwrap_single_use(cases.find(PropertyRef::from(value)).map_or(otherwise, |i| &outputs[i]));
        }
    }
    if delims.is_empty() && has_bindings {
        return None;
    }
    // A split can assert that its input is a string. The delimiter guard
    // makes these two plans defer missing and non-string values to the tree.
    if !delims.is_empty()
        && e.ty == Type::String
        && let Node::Assertion { args, .. } = &e.node
    {
        let [arg] = args.as_slice() else { return None };
        let text = Text::compile_input(arg, None, false)?;
        return matches!(text, Text::Property(_) | Text::First(_, _, false)).then_some(text);
    }
    Text::compile_input(e, None, false)
}

fn index_of_guard(test: &Expr) -> Option<(&Arc<str>, &Expr)> {
    let Node::Comparison { op: CmpOp::Ne, lhs, rhs, collator: None, .. } = &unwrap_single_use(test).node else {
        return None;
    };
    let candidate = if matches!(unwrap_single_use(rhs).node, Node::Literal(Value::Number(n)) if n == -1.0) {
        lhs
    } else if matches!(unwrap_single_use(lhs).node, Node::Literal(Value::Number(n)) if n == -1.0) {
        rhs
    } else {
        return None;
    };
    let Node::IndexOf { needle, haystack, from: None, .. } = &unwrap_single_use(candidate).node else {
        return None;
    };
    let delim = literal_string(unwrap_single_use(needle))?;
    (!delim.is_empty()).then_some((delim, haystack))
}

fn literal_string(e: &Expr) -> Option<&Arc<str>> {
    let Node::Literal(Value::String(s)) = &e.node else { return None };
    Some(s)
}

fn equality(e: &Expr) -> Option<(Arc<str>, Arc<str>)> {
    let Node::Comparison { op: CmpOp::Eq, lhs, rhs, collator: None, .. } = &unwrap_single_use(e).node else {
        return None;
    };
    if let (Some(k), Some(v)) = (property(lhs, "get"), literal_string(rhs)) {
        return Some((k, v.clone()));
    }
    Some((property(rhs, "get")?, literal_string(lhs)?.clone()))
}

fn global_equality(e: &Expr) -> Option<(&str, &str)> {
    let Node::Comparison { op: CmpOp::Eq, lhs, rhs, collator: None, .. } = &unwrap_single_use(e).node else {
        return None;
    };
    if let (Node::GlobalState(k), Some(v)) = (&unwrap_single_use(lhs).node, literal_string(rhs)) {
        return Some((k.as_str(), v.as_ref()));
    }
    if let (Some(v), Node::GlobalState(k)) = (literal_string(lhs), &unwrap_single_use(rhs).node) {
        return Some((k.as_str(), v.as_ref()));
    }
    None
}

fn is_simple_case_test(e: &Expr) -> bool {
    let e = unwrap_single_use(e);
    matches!(e.node, Node::Literal(Value::Bool(_)))
        || property(e, "has").is_some()
        || equality(e).is_some()
        || global_equality(e).is_some()
}

fn eval_simple_case_test(e: &Expr, ctx: &EvalContext) -> Option<bool> {
    let e = unwrap_single_use(e);
    if let Node::Literal(Value::Bool(b)) = e.node {
        return Some(b);
    }
    if let Some(key) = property_key(e, "has").and_then(literal_string) {
        return Some(ctx.properties()?.contains_key(key));
    }
    if let Node::Comparison { op: CmpOp::Eq, lhs, rhs, collator: None, .. } = &e.node {
        if let (Some(key), Some(expected)) = (property_key(lhs, "get").and_then(literal_string), literal_string(rhs)) {
            return Some(ctx.properties()?.get(key).and_then(PropertyRef::as_str) == Some(expected.as_ref()));
        }
        if let (Some(expected), Some(key)) = (literal_string(lhs), property_key(rhs, "get").and_then(literal_string)) {
            return Some(ctx.properties()?.get(key).and_then(PropertyRef::as_str) == Some(expected.as_ref()));
        }
        if let Some((key, expected)) = global_equality(e) {
            let globals = ctx.globals();
            return Some(globals.lookup_state(key, globals.state_defaults.as_deref()).as_str() == Some(expected));
        }
    }
    None
}

fn is_supported_match_input(e: &Expr) -> bool {
    let e = unwrap_single_use(e);
    property(e, "get").is_some()
        || matches!(e.node, Node::GlobalState(_) | Node::Compound { name: "geometry-type", .. })
}

fn eval_match_input<'a>(e: &Expr, ctx: &'a EvalContext) -> Option<Option<PropertyRef<'a>>> {
    let e = unwrap_single_use(e);
    if let Some(key) = property_key(e, "get").and_then(literal_string) {
        return Some(ctx.properties()?.get(key));
    }
    match &e.node {
        Node::GlobalState(key) => {
            let globals = ctx.globals();
            Some(Some(PropertyRef::from(globals.lookup_state(key, globals.state_defaults.as_deref()))))
        }
        Node::Compound { name: "geometry-type", .. } => {
            Some(ctx.geometry_type().map(|g| PropertyRef::String(crate::PropertyString::Borrowed(g.as_str()))))
        }
        _ => None,
    }
}

impl ConditionalKeys {
    fn compile(args: &[Expr]) -> Option<Self> {
        if args.is_empty() {
            return None;
        }
        let mut cond: Option<(Arc<str>, Arc<str>)> = None;
        let mut yes = Vec::new();
        let mut no = Vec::new();
        let check_cond = |cond: &mut Option<(Arc<str>, Arc<str>)>, k: Arc<str>, v: Arc<str>| -> Option<()> {
            if let Some((ek, ev)) = cond {
                if *ek != k || *ev != v {
                    return None;
                }
            } else {
                *cond = Some((k, v));
            }
            Some(())
        };
        for (i, item) in args.iter().enumerate() {
            let item = unwrap_single_use(item);
            let last = i + 1 == args.len();
            if let Some(input) = property_key(item, "get")
                && let Node::Case { branches, otherwise } = &unwrap_single_use(input).node
            {
                let [(test, value)] = branches.as_slice() else { return None };
                let (k, v) = equality(test)?;
                check_cond(&mut cond, k, v)?;
                yes.push(literal_string(value)?.clone());
                no.push(literal_string(otherwise)?.clone());
            } else if let Node::Case { branches, otherwise } = &item.node {
                let [(test, value)] = branches.as_slice() else { return None };
                let (k, v) = equality(test)?;
                check_cond(&mut cond, k, v)?;
                let formatted = item.ty == Type::Formatted;
                append_keys(value, last || formatted, &mut yes)?;
                append_keys(otherwise, last || formatted, &mut no)?;
                if formatted {
                    // Formatted is never null, so coalesce stops here and trailing args are unreachable.
                    break;
                }
            } else {
                append_keys(item, last, &mut yes)?;
                append_keys(item, last, &mut no)?;
            }
        }
        let (key, expected) = cond?;
        Some(Self { key, expected, yes, no })
    }
}

// Formatting a missing value yields an empty label, which stops coalesce.
// Only a terminal conversion can be moved after the property lookups.
fn append_keys(mut e: &Expr, last: bool, keys: &mut Vec<Arc<str>>) -> Option<()> {
    e = unwrap_single_use(e);
    if last
        && e.ty == Type::Formatted
        && let Node::Coercion { args, .. } = &e.node
    {
        let [input] = args.as_slice() else { return None };
        e = unwrap_single_use(input);
    }
    if let Node::Coalesce(args) = &e.node {
        for (i, arg) in args.iter().enumerate() {
            append_keys(arg, last && i + 1 == args.len(), keys)?;
        }
    } else {
        keys.push(property(e, "get")?);
    }
    Some(())
}

#[derive(Debug, PartialEq, Eq)]
enum Part {
    Property(Arc<str>),
    // Reuse the value fetched by the branch's successful `has` test.
    Tested,
    Literal(Arc<str>),
}

impl Part {
    fn borrowed_text<'a>(&'a self, props: &'a Properties, tested: Option<PropertyRef<'a>>) -> Option<&'a str> {
        let value = match self {
            Self::Literal(text) => return Some(text),
            Self::Property(key) => props.get(key),
            Self::Tested => tested,
        };
        match value {
            None | Some(PropertyRef::Null) => Some(""),
            Some(value) => value.as_str(),
        }
    }
}

fn property_key<'a>(e: &'a Expr, op: &str) -> Option<&'a Expr> {
    let Node::Compound { name, args, .. } = &e.node else { return None };
    let [key] = args.as_ref() else { return None };
    (*name == op).then_some(key)
}

fn property(e: &Expr, op: &str) -> Option<Arc<str>> {
    literal_string(property_key(e, op)?).cloned()
}

fn prop_to_string(value: PropertyRef<'_>, limit: bool) -> Option<String> {
    if let PropertyRef::String(s) = value {
        return Some(s.to_string());
    }
    if limit {
        let mut text = String::new();
        value.try_append_text(&mut text, MAX_BUILT_STRING)?;
        Some(text)
    } else {
        Some(value.to_js_string())
    }
}

fn compile_name_eq(test: &Expr, state: Option<&Arc<Object>>, depth: usize) -> Option<CaseTest> {
    let Node::Comparison { op: CmpOp::Eq, lhs, rhs, collator: None, .. } = &unwrap_single_use(test).node else {
        return None;
    };
    let (expr, expected) = if let Some(s) = literal_string(rhs) {
        (lhs, s)
    } else {
        let s = literal_string(lhs)?;
        (rhs, s)
    };
    if unwrap_single_use(expr).ty != Type::String {
        return None;
    }
    Some(CaseTest::NameEq(Box::new(NameExpr::compile(expr, state, depth)?), expected.clone()))
}

fn compile_case_tests(branches: &[(Expr, Expr)], state: Option<&Arc<Object>>, depth: usize) -> Option<Vec<CaseTest>> {
    if branches.len() > 32 {
        return None;
    }
    let mut tests = Vec::new();
    let mut has_compiled = false;
    for (test, _) in branches {
        if is_simple_case_test(test) {
            tests.push(CaseTest::Ast);
        } else if test.ty == Type::Boolean
            && let Some(prog) = Program::build(test, state)
            && prog.kind == super::Boolean
            && !prog.inputs.reads_supported_script()
        {
            has_compiled = true;
            tests.push(CaseTest::Compiled(prog));
        } else {
            let eq = compile_name_eq(test, state, depth)?;
            has_compiled = true;
            tests.push(eq);
        }
    }
    if !has_compiled {
        tests.clear();
    }
    Some(tests)
}

fn unwrap_select_expr(mut e: &Expr) -> &Expr {
    loop {
        e = unwrap_single_use(e);
        match &e.node {
            Node::Coercion { args, .. } if matches!(e.ty, Type::Formatted | Type::String) && args.len() == 1 => {
                e = &args[0];
            }
            _ => return e,
        }
    }
}

impl Label {
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(crate) fn build(e: &Expr, state: Option<&Arc<Object>>) -> Option<Arc<Self>> {
        if !matches!(e.ty, Type::Formatted | Type::ResolvedImage)
            || super::mode() == 0
            || matches!(e.node, Node::Literal(_))
        {
            return None;
        }
        let plan = Self::compile(e, state, 0, false)?;
        super::count(1);
        Some(Arc::new(plan))
    }

    fn compile(e: &Expr, state: Option<&Arc<Object>>, depth: usize, limit: bool) -> Option<Self> {
        if depth > 16 {
            return None;
        }
        let e = unwrap_single_use(e);
        let next = |arm: &Expr, lim: bool| Self::compile(arm, state, depth + 1, lim);
        // Unwrap Formatted / to-string coercions around selection trees so zoom steps
        // and case/match branches keep exact `to-string` limit behavior on their leaves.
        if !limit
            && e.ty == Type::Formatted
            && let Node::Coercion { args, .. } = &e.node
            && let [inner] = args.as_slice()
        {
            let inner = unwrap_single_use(inner);
            if inner.ty == Type::String
                && let Node::Coercion { args: sargs, .. } = &inner.node
                && let [inner2] = sargs.as_slice()
                && matches!(unwrap_single_use(inner2).node, Node::Case { .. } | Node::Match { .. } | Node::Step { .. })
            {
                return Self::compile(inner2, state, depth, true);
            }
            if matches!(inner.node, Node::Case { .. } | Node::Match { .. } | Node::Step { .. }) {
                return Self::compile(inner, state, depth, false);
            }
        }
        // Keep the original expression's typed table and stop labels. The
        // compiled children follow the same order, with the fallback last.
        let (tests, children) = match &e.node {
            Node::Match { input, outputs, otherwise, .. } if is_supported_match_input(input) => {
                let mut children = Vec::with_capacity(outputs.len() + 1);
                for arm in outputs {
                    children.push(next(arm, limit)?);
                }
                children.push(next(otherwise, limit)?);
                (Vec::new(), children)
            }
            Node::Step { input, outputs, .. } if input.compound_name() == Some("zoom") => {
                let mut children = Vec::with_capacity(outputs.len());
                for arm in outputs {
                    children.push(next(arm, limit)?);
                }
                (Vec::new(), children)
            }
            Node::Case { branches, otherwise } => {
                if !limit
                    && matches!(e.ty, Type::Formatted | Type::String)
                    && let Some(single) = Single::build(e)
                {
                    return Some(Self::Single(single));
                }
                let tests = compile_case_tests(branches, state, depth + 1)?;
                let mut children = Vec::with_capacity(branches.len() + 1);
                for (_, arm) in branches {
                    children.push(next(arm, limit)?);
                }
                children.push(next(otherwise, limit)?);
                (tests, children)
            }
            Node::Coalesce(args) if e.ty == Type::ResolvedImage && !args.is_empty() && args.len() <= 16 => {
                let mut items = Vec::with_capacity(args.len());
                for arm in args {
                    items.push(next(arm, false)?);
                }
                return Some(Self::ImageCoalesce(items));
            }
            Node::Literal(Value::Null) if e.ty == Type::ResolvedImage => return Some(Self::Null),
            Node::Image(name) if name.ty == Type::String => {
                return Some(Self::Image(NameExpr::compile(name, state, depth + 1)?));
            }
            _ if e.ty == Type::ResolvedImage => return None,
            _ => return Self::leaf(e, limit),
        };
        Some(Self::Select { tests, children })
    }

    pub(super) fn select<'a>(
        &'a self,
        mut e: &'a Expr,
        ctx: &EvalContext,
        defaults: Option<&Object>,
    ) -> Option<(&'a Self, &'a Expr)> {
        let mut plan = self;
        while let Self::Select { tests, children } = plan {
            let (index, child) = select_branch(unwrap_select_expr(e), tests, ctx, defaults)?;
            plan = children.get(index)?;
            e = child;
        }
        Some((plan, e))
    }

    pub(super) fn eval(
        &self,
        e: &Expr,
        ctx: &EvalContext,
        defaults: Option<&Object>,
    ) -> Option<crate::expr::EvalResult> {
        let (leaf, node) = self.select(e, ctx, defaults)?;
        match leaf {
            Self::Null => Some(Ok(Value::Null)),
            Self::Image(name_expr) => {
                let Node::Image(inner) = &unwrap_single_use(node).node else { return None };
                name_expr.resolve(inner, ctx, defaults).map(Ok)
            }
            Self::ImageCoalesce(items) => Self::eval_image_coalesce(items, node, ctx, defaults),
            Self::Single(single) => single.evaluate(ctx.properties()?).map(|f| Ok(Value::Formatted(f))),
            Self::Sections(parts) => sections::evaluate(parts, ctx.properties()?).map(|f| Ok(Value::Formatted(f))),
            Self::Select { .. } => None,
        }
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn eval_image_coalesce(
        items: &[Self],
        node: &Expr,
        ctx: &EvalContext,
        defaults: Option<&Object>,
    ) -> Option<crate::expr::EvalResult> {
        let Node::Coalesce(args) = &unwrap_single_use(node).node else { return None };
        if items.len() != args.len() {
            return None;
        }
        let mut requested: Option<String> = None;
        for (i, (item, arg)) in items.iter().zip(args).enumerate() {
            // Once an earlier candidate queries the host, any later bailout
            // evaluates only the current candidate on the tree so earlier
            // host lookups are never replayed.
            let candidate = match item.select(arg, ctx, defaults) {
                Some((Self::Image(name_expr), sub_node)) => {
                    if let Node::Image(inner) = &unwrap_single_use(sub_node).node
                        && let Some(name) = name_expr.build_name(inner, ctx, defaults)
                    {
                        if name.is_empty() {
                            continue;
                        }
                        if ctx.has_image(&name) {
                            return Some(Ok(Value::ResolvedImage(Arc::new(ResolvedImage { name, available: true }))));
                        }
                        let first = requested.get_or_insert(name);
                        if i + 1 == items.len() {
                            return Some(Ok(Value::from(first.as_str())));
                        }
                        continue;
                    }
                    None
                }
                Some((other, sub_node)) => other.eval(sub_node, ctx, defaults),
                None => None,
            };
            let first = match candidate.unwrap_or_else(|| arg.evaluate(ctx)) {
                Ok(Value::Null) => continue,
                Ok(Value::ResolvedImage(img)) if !img.available => requested.get_or_insert_with(|| img.name.clone()),
                other => return Some(other),
            };
            if i + 1 == items.len() {
                return Some(Ok(Value::from(first.as_str())));
            }
        }
        Some(Ok(Value::Null))
    }

    fn leaf(e: &Expr, limit: bool) -> Option<Self> {
        if limit {
            return Some(Self::Single(Single::build_input(e, true)?));
        }
        let e = unwrap_single_use(e);
        let body = match &e.node {
            Node::Let { bindings, result } if bindings.len() == 1 => result.as_ref(),
            _ => e,
        };
        let plan = match &body.node {
            Node::Format(parts) if parts.len() > 1 => Self::Sections(sections::compile(parts)?),
            _ => Self::Single(Single::build(e)?),
        };
        Some(plan)
    }

    #[cfg(test)]
    pub(super) fn evaluate(&self, props: &Properties) -> Option<Arc<Formatted>> {
        match self {
            Self::Select { .. } | Self::Image(_) | Self::ImageCoalesce(_) | Self::Null => None,
            Self::Single(single) => single.evaluate(props),
            Self::Sections(parts) => sections::evaluate(parts, props),
        }
    }
}

impl Single {
    fn build_input(e: &Expr, limit: bool) -> Option<Self> {
        let otherwise = Text::compile_input(e, None, limit)?;
        Some(Self { branches: Vec::new(), otherwise, delims: Vec::new(), empty: Formatted::plain(String::new()) })
    }

    fn build(e: &Expr) -> Option<Self> {
        let mut branches = Vec::new();
        let mut delims = Vec::new();
        let otherwise = match &e.node {
            Node::Case { branches: tests, otherwise } => {
                if let [(test, _)] = tests.as_slice()
                    && let Some((delim, haystack)) = index_of_guard(test)
                {
                    let hay_text = Text::compile_input(haystack, None, false)?;
                    let out_text = if e.ty == Type::Formatted {
                        Text::compile(otherwise, None)?
                    } else {
                        Text::compile_input(otherwise, None, false)?
                    };
                    if hay_text != out_text {
                        return None;
                    }
                    delims.push(delim.clone());
                    out_text
                } else {
                    for (test, output) in tests {
                        let key = property(test, "has")?;
                        let text = Text::compile(output, Some(&key))?;
                        branches.push((key, text));
                    }
                    Text::compile(otherwise, None)?
                }
            }
            Node::Coercion { .. } | Node::Let { .. } => normalized_text(e, &mut delims)?,
            _ => Text::compile(e, None)?,
        };
        Some(Self { branches, otherwise, delims, empty: Formatted::plain(String::new()) })
    }

    fn evaluate(&self, props: &Properties) -> Option<Arc<Formatted>> {
        let (output, tested) = self
            .branches
            .iter()
            .find_map(|(key, text)| props.get(key).map(|value| (text, Some(value))))
            .unwrap_or((&self.otherwise, None));
        let text = match output {
            Text::Literal(s) => s.to_string(),
            Text::Property(key) => match props.get(key) {
                None | Some(PropertyRef::Null) => return self.delims.is_empty().then(|| self.empty.clone()),
                Some(PropertyRef::String(s)) => s.to_string(),
                Some(PropertyRef::Other(Value::ResolvedImage(_))) => return None,
                Some(_) if !self.delims.is_empty() => return None,
                Some(v) => v.to_js_string(),
            },
            Text::StringProperty(key) => {
                let value = props.get(key).unwrap_or(PropertyRef::Null);
                prop_to_string(value, true)?
            }
            Text::First(keys, fallback, limit) => {
                first_text(props, keys, fallback.as_deref(), *limit, !self.delims.is_empty())?
            }
            Text::Conditional(plan) => {
                let matches = props.get(&plan.key).and_then(PropertyRef::as_str) == Some(&plan.expected);
                first_text(props, if matches { &plan.yes } else { &plan.no }, None, false, !self.delims.is_empty())?
            }
            Text::Concat(parts) => {
                if let [left, Part::Literal(separator), right] = parts.as_slice()
                    && let Some(left) = left.borrowed_text(props, tested)
                    && let Some(right) = right.borrowed_text(props, tested)
                {
                    let len = left.len().saturating_add(separator.len()).saturating_add(right.len());
                    if len > MAX_BUILT_STRING {
                        return None;
                    }
                    let mut out = String::with_capacity(len);
                    out.push_str(left);
                    out.push_str(separator);
                    out.push_str(right);
                    out
                } else {
                    let mut out = String::with_capacity(32);
                    for part in parts {
                        match part {
                            Part::Tested => tested?.try_append_text(&mut out, MAX_BUILT_STRING)?,
                            Part::Literal(s) => {
                                if s.len() > MAX_BUILT_STRING - out.len() {
                                    return None;
                                }
                                out.push_str(s);
                            }
                            Part::Property(key) => {
                                if let Some(value) = props.get(key) {
                                    value.try_append_text(&mut out, MAX_BUILT_STRING)?;
                                }
                            }
                        }
                    }
                    out
                }
            }
        };
        if !self.delims.is_empty()
            && (text.len() > MAX_BUILT_STRING || self.delims.iter().any(|d| text.contains(d.as_ref())))
        {
            return None;
        }
        Some(if text.is_empty() { self.empty.clone() } else { Formatted::plain(text) })
    }
}

fn first_text(
    props: &Properties,
    keys: &[Arc<str>],
    fallback: Option<&str>,
    limit: bool,
    strict: bool,
) -> Option<String> {
    for key in keys {
        match props.get(key) {
            None | Some(PropertyRef::Null) => continue,
            Some(PropertyRef::String(s)) => return Some(s.to_string()),
            Some(_) if strict && !limit => return None,
            // coalesce tracks unavailable images and their fallback names.
            Some(PropertyRef::Other(Value::ResolvedImage(_))) => return None,
            Some(v) => return prop_to_string(v, limit),
        }
    }
    match fallback {
        Some(s) => Some(s.to_string()),
        None if strict && !limit => None,
        None => Some(String::new()),
    }
}

impl Text {
    fn compile(e: &Expr, tested: Option<&Arc<str>>) -> Option<Self> {
        let e = unwrap_single_use(e);
        if e.ty != Type::Formatted {
            return None;
        }
        match &e.node {
            Node::Literal(Value::Formatted(f)) => {
                let [s] = f.sections.as_slice() else { return None };
                if s.image.is_some()
                    || s.scale.is_some()
                    || s.font_stack.is_some()
                    || s.text_color.is_some()
                    || s.vertical_align.is_some()
                {
                    return None;
                }
                Some(Self::Literal(Arc::from(s.text.as_str())))
            }
            Node::Coercion { args, .. } => {
                let [input] = args.as_slice() else { return None };
                Self::compile_input(input, tested, false)
            }
            Node::Format(sections) => {
                let [s] = sections.as_slice() else { return None };
                if s.scale.is_some() || s.font.is_some() || s.text_color.is_some() || s.vertical_align.is_some() {
                    return None;
                }
                Self::compile_input(&s.content, tested, false)
            }
            _ => None,
        }
    }

    fn compile_input(mut input: &Expr, tested: Option<&Arc<str>>, mut limit: bool) -> Option<Self> {
        input = unwrap_single_use(input);
        if input.ty == Type::String
            && let Node::Coercion { args, .. } = &input.node
        {
            let [arg] = args.as_slice() else { return None };
            input = unwrap_single_use(arg);
            limit = true;
        }
        match &input.node {
            Node::Literal(Value::String(s)) => Some(Self::Literal(s.clone())),
            Node::Coalesce(args) => {
                if !limit && let Some(plan) = ConditionalKeys::compile(args) {
                    return Some(Self::Conditional(Box::new(plan)));
                }
                let mut flat = Vec::with_capacity(args.len());
                fn flatten<'a>(args: &'a [Expr], out: &mut Vec<&'a Expr>) {
                    for arg in args {
                        let arg = unwrap_single_use(arg);
                        if let Node::Coalesce(inner) = &arg.node {
                            flatten(inner, out);
                        } else {
                            out.push(arg);
                        }
                    }
                }
                flatten(args, &mut flat);
                let mut keys = Vec::with_capacity(flat.len());
                let mut fallback = None;
                for arg in flat {
                    if matches!(arg.node, Node::Literal(Value::Null)) {
                        continue;
                    }
                    if let Some(k) = property(arg, "get") {
                        keys.push(k);
                    } else {
                        fallback = Some(literal_string(arg)?.clone());
                        break;
                    }
                }
                Some(Self::First(keys, fallback, limit))
            }
            Node::Compound { name, args, .. } if *name == "concat" => {
                fn collect_parts(args: &[Expr], tested: Option<&Arc<str>>, out: &mut Vec<Part>) -> Option<()> {
                    for arg in args {
                        let arg = unwrap_single_use(arg);
                        match &arg.node {
                            Node::Literal(Value::String(s)) => out.push(Part::Literal(s.clone())),
                            Node::Compound { name, args: inner, .. } if *name == "concat" => {
                                collect_parts(inner, tested, out)?;
                            }
                            _ => {
                                let k = property(arg, "get")?;
                                out.push(if Some(&k) == tested { Part::Tested } else { Part::Property(k) });
                            }
                        }
                    }
                    Some(())
                }
                let mut parts = Vec::with_capacity(args.len());
                collect_parts(args, tested, &mut parts)?;
                Some(Self::Concat(parts))
            }
            _ => property(input, "get").map(if limit { Self::StringProperty } else { Self::Property }),
        }
    }
}

#[cfg(any(test, feature = "internal-verify-vm"))]
pub(super) fn verify(actual: &Arc<Formatted>, reference: Value) {
    assert!(Value::Formatted(actual.clone()).structural_eq(&reference), "{actual:?} != {reference:?}");
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Corrupt, Reader, Result, Wire, Writer};

    record!(ConditionalKeys { key, expected, yes, no });

    variants!(Part {
        0 => Property(a),
        1 => Tested,
        2 => Literal(a),
    });

    variants!(Text {
        0 => Literal(a),
        1 => Property(a),
        2 => StringProperty(a),
        3 => First(a, b, c),
        4 => Conditional(a),
        5 => Concat(a),
    });

    variants!(CaseTest {
        0 => Ast,
        1 => Compiled(a),
        2 => NameEq(a, b),
    });

    variants!(NameExpr {
        0 => Literal(a),
        1 => Property(a),
        2 => AssertedString(a),
        3 => Global(a),
        4 => Number(a),
        5 => Compiled(a),
        6 => Concat(a),
        7 => Select { tests, children },
    });

    fn validate_tests(tests: &[CaseTest], children_len: usize) -> Result<()> {
        if children_len == 0 || (!tests.is_empty() && tests.len() + 1 != children_len) {
            return Err(Corrupt);
        }
        for t in tests {
            match t {
                CaseTest::Ast => {}
                CaseTest::Compiled(p) if p.kind != super::super::Boolean || p.inputs.reads_supported_script() => {
                    return Err(Corrupt);
                }
                CaseTest::Compiled(_) => {}
                CaseTest::NameEq(name, _) => validate_name(name)?,
            }
        }
        Ok(())
    }

    fn validate_name(expr: &NameExpr) -> Result<()> {
        match expr {
            NameExpr::Number(p) if p.kind != super::super::Number || p.inputs.reads_supported_script() => Err(Corrupt),
            NameExpr::Compiled(p) if p.kind != super::super::Choice || p.inputs.reads_supported_script() => {
                Err(Corrupt)
            }
            NameExpr::Concat(parts) => {
                for p in parts {
                    validate_name(p)?;
                }
                Ok(())
            }
            NameExpr::Select { tests, children } => {
                validate_tests(tests, children.len())?;
                for child in children {
                    validate_name(child)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn validate_label(label: &Label) -> Result<()> {
        match label {
            Label::Single(_) | Label::Sections(_) | Label::Null => Ok(()),
            Label::Select { tests, children } => {
                validate_tests(tests, children.len())?;
                for child in children {
                    validate_label(child)?;
                }
                Ok(())
            }
            Label::Image(name) => validate_name(name),
            Label::ImageCoalesce(items) => {
                if items.is_empty() {
                    return Err(Corrupt);
                }
                for item in items {
                    validate_label(item)?;
                }
                Ok(())
            }
        }
    }

    impl Wire for Label {
        fn put(&self, w: &mut Writer) -> Result<()> {
            match self {
                Label::Single(a) => {
                    w.put(&0u8)?;
                    w.put(a)
                }
                Label::Sections(a) => {
                    w.put(&1u8)?;
                    w.put(a)
                }
                Label::Select { tests, children } => {
                    w.put(&2u8)?;
                    w.put(tests)?;
                    w.put(children)
                }
                Label::Image(a) => {
                    w.put(&3u8)?;
                    w.put(a)
                }
                Label::ImageCoalesce(a) => {
                    w.put(&4u8)?;
                    w.put(a)
                }
                Label::Null => w.put(&5u8),
            }
        }

        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let label = match u8::get(r)? {
                0 => Label::Single(r.get()?),
                1 => Label::Sections(r.get()?),
                2 => Label::Select { tests: r.get()?, children: r.get()? },
                3 => Label::Image(r.get()?),
                4 => Label::ImageCoalesce(r.get()?),
                5 => Label::Null,
                _ => return Err(Corrupt),
            };
            validate_label(&label)?;
            Ok(label)
        }
    }

    impl Wire for Single {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.branches)?;
            w.put(&self.otherwise)?;
            w.put(&self.delims)
        }

        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let branches = r.get()?;
            let otherwise = r.get()?;
            let delims: Vec<Arc<str>> = r.get()?;
            if delims.iter().any(|d| d.is_empty()) {
                return Err(Corrupt);
            }
            Ok(Self { branches, otherwise, delims, empty: Formatted::plain(String::new()) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EvalContext, Feature, Properties, compile_expression};
    use serde_json::{Value as Json, json};

    fn compile(input: Json) -> crate::Expression {
        compile_expression(&input, &json!({"type":"formatted"}), None).unwrap()
    }

    fn feature(data: Json) -> Feature {
        let Value::Object(values) = Value::from_json(&data) else { unreachable!() };
        Feature { properties: Properties::Object(values), ..Feature::default() }
    }

    fn two_names() -> Json {
        json!(["let", "v", ["get", "a"], [
            "format", ["var", "v"], {"font-scale": 1}, "\n", "",
            ["case", ["==", ["var", "v"], ["get", "b"]], "", ["coalesce", ["get", "b"], ""]],
            {"font-scale": 0.75}
        ]])
    }

    #[test]
    fn formatted_sections_preserve_boundaries_and_scales() {
        let mut longer = two_names();
        longer[3].as_array_mut().unwrap().extend([json!("\n"), json!(["get", "c"]), json!("!")]);
        for input in [
            two_names(),
            longer,
            json!(["format", "(", ["get", "a"], {}, ")", ["coalesce", ["get", "b"], ""], {"font-scale": 1.25}]),
        ] {
            let e = compile(input);
            let plan = e.label.as_ref().unwrap();
            let mut scan = e.scan();
            for data in [
                json!({"a":"東京","b":"Tokyo","c":"山"}),
                json!({"a":"東京","b":"東京"}),
                json!({"a":"","b":null}),
                json!({"a":null,"b":""}),
                json!({"a":"A"}),
                json!({"b":"B"}),
                json!({}),
            ] {
                for f in [feature(data.clone()), crate::compiler::checks::feature(data)] {
                    let ctx = EvalContext::new(&f);
                    let expected = e.eval_tree(&ctx).unwrap();
                    assert!(scan.try_evaluate(&ctx).unwrap().structural_eq(&expected));
                    verify(&plan.evaluate(&f.properties).unwrap(), expected);
                }
            }
        }
    }

    #[test]
    fn sections_defer_scalar_conversion_assertions_and_binding_errors() {
        let e = compile(two_names());
        let plan = e.label.as_ref().unwrap();
        for data in [json!({"a":false}), json!({"a":7,"b":7}), json!({"a":"A","b":12}), json!({"a":[1]})] {
            for f in [feature(data.clone()), crate::compiler::checks::feature(data)] {
                assert!(plan.evaluate(&f.properties).is_none());
                let ctx = EvalContext::new(&f);
                match e.eval_tree(&ctx) {
                    Ok(expected) => assert!(e.try_evaluate(&ctx).unwrap().structural_eq(&expected)),
                    Err(error) => assert_eq!(e.try_evaluate(&ctx).unwrap_err(), error),
                }
            }
        }
        let oversized = Value::from("x".repeat(crate::MAX_BOUND_BYTES - size_of::<Value>() + 1));
        let props = crate::Object::from_iter([("a".into(), oversized)]);
        let f = Feature::new(Properties::Object(Arc::new(props)));
        assert!(plan.evaluate(&f.properties).is_none());
        let ctx = EvalContext::new(&f);
        assert_eq!(e.try_evaluate(&ctx).unwrap_err(), e.eval_tree(&ctx).unwrap_err());
    }

    #[test]
    fn sections_reject_unrelated_comparisons_and_dynamic_formatting() {
        for (path, replacement) in [
            (&[1, 1][..], json!(["get", "c"])),
            (&[1, 2][..], json!(["get", "c"])),
            (&[2][..], json!("same")),
            (&[3, 2][..], json!("missing")),
        ] {
            let mut input = two_names();
            let mut slot = &mut input[3][5];
            for &i in path {
                slot = &mut slot[i];
            }
            *slot = replacement;
            assert!(compile(input).label.is_none());
        }
        for input in [
            json!(["format", "a", ["get","b"], {"font-scale":["get","scale"]}]),
            json!(["format", "a", ["get","b"], {"text-color":["get","color"]}]),
            json!(["format", ["get","a"], {"vertical-align":"top"}, "b"]),
            json!(["format", ["get", "a"], ["image", "icon"]]),
            json!([
                "format",
                ["get", "a"],
                ["case", ["==", ["get", "a"], ["get", "b"], ["collator", {}]], "", ["coalesce", ["get", "b"], ""]]
            ]),
        ] {
            assert!(compile(input).label.is_none());
        }
    }

    #[test]
    fn labels_preserve_presence_nulls_and_scalar_conversion() {
        let e = compile(json!([
            "case",
            ["has", "local"],
            ["concat", ["get", "latin"], " ／ ", ["get", "local"]],
            ["has", "short"],
            ["get", "short"],
            ["coalesce", ["get", "en"], ["get", "name"]]
        ]));
        let program = e.label.as_ref().unwrap();
        for (data, expected) in [
            (json!({"latin":"Tokyo","local":"東京"}), "Tokyo ／ 東京"),
            (json!({"local":null,"short":"ignored"}), " ／ "),
            (json!({"short":false}), "false"),
            (json!({"en":null,"name":"Львів"}), "Львів"),
            (json!({"en":0,"name":"unused"}), "0"),
            (json!({"en":"","name":"unused"}), ""),
            (json!({}), ""),
        ] {
            let f = feature(data);
            let ctx = EvalContext::new(&f);
            let got = program.evaluate(&f.properties).unwrap();
            assert_eq!(got.sections[0].text, expected);
            verify(&got, e.eval_tree(&ctx).unwrap());
            let Value::Formatted(v) = e.try_evaluate(&ctx).unwrap() else { unreachable!() };
            verify(&v, e.eval_tree(&ctx).unwrap());
        }
    }

    #[test]
    fn explicit_string_labels_match_tree_for_objects_and_tags() {
        let e = compile(json!(["to-string", ["get", "ref"]]));
        let plan = e.label.as_ref().unwrap();
        for data in [
            json!({}),
            json!({"ref":null}),
            json!({"ref":false}),
            json!({"ref":-0.0}),
            json!({"ref":12.5}),
            json!({"ref":"東京"}),
            json!({"ref":["a", 1]}),
            json!({"ref":{"name":"山"}}),
            json!({"ref":"x".repeat(MAX_BUILT_STRING + 1)}),
            // JSON brackets and quotes add four bytes.
            json!({"ref":["x".repeat(MAX_BUILT_STRING - 4)]}),
        ] {
            for f in [feature(data.clone()), crate::compiler::checks::feature(data)] {
                let ctx = EvalContext::new(&f);
                let got = plan.evaluate(&f.properties).unwrap();
                verify(&got, e.eval_tree(&ctx).unwrap());
                let Value::Formatted(v) = e.try_evaluate(&ctx).unwrap() else { unreachable!() };
                verify(&v, e.eval_tree(&ctx).unwrap());
            }
        }
    }

    #[test]
    fn oversized_string_labels_fall_back_for_the_original_error() {
        let e = compile(json!(["to-string", ["get", "ref"]]));
        let data = json!({"ref":["x".repeat(MAX_BUILT_STRING - 3)]});
        for f in [feature(data.clone()), crate::compiler::checks::feature(data)] {
            let ctx = EvalContext::new(&f);
            assert!(e.label.as_ref().unwrap().evaluate(&f.properties).is_none());
            assert_eq!(e.try_evaluate(&ctx).unwrap_err(), e.eval_tree(&ctx).unwrap_err());
        }
    }

    #[test]
    fn conditional_keys_select_ordered_fallbacks() {
        let test = json!(["==", ["get", "kind"], "park"]);
        let e = compile(json!([
            "coalesce",
            ["get", ["case", test, "title", "short"]],
            ["case", test, ["get", "alt"], ["coalesce", ["get", "title"], ["get", "alt"]]]
        ]));
        let plan = e.label.as_ref().unwrap();
        for (data, expected) in [
            (json!({"kind":"park","title":"A","short":"B"}), "A"),
            (json!({"kind":"park","title":null,"short":"B","alt":"C"}), "C"),
            (json!({"kind":"other","short":false,"title":"A"}), "false"),
            (json!({"kind":1,"title":0,"alt":"C"}), "0"),
            (json!({"short":"","title":"A"}), ""),
            (json!({"short":null,"alt":"C"}), "C"),
            (json!({}), ""),
        ] {
            for f in [feature(data.clone()), crate::compiler::checks::feature(data)] {
                let ctx = EvalContext::new(&f);
                let got = plan.evaluate(&f.properties).unwrap();
                assert_eq!(got.sections[0].text, expected);
                verify(&got, e.eval_tree(&ctx).unwrap());
            }
        }
    }

    #[test]
    fn conditional_keys_reject_unrelated_tests_and_nonterminal_formatting() {
        let test = json!(["==", ["get", "kind"], "park"]);
        let key = json!(["get", ["case", test, "title", "short"]]);
        for other in [
            json!(["==", ["get", "kind"], "lake"]),
            json!(["==", ["get", "type"], "park"]),
            json!(["==", ["get", "kind"], "park", ["collator", {"case-sensitive":false}]]),
        ] {
            let e = compile(json!(["coalesce", key, ["case", other, ["get", "a"], ["get", "b"]]]));
            assert!(e.label.is_none());
        }
        // A formatted `case` is never null, so coalesce stops there and ignores trailing arguments.
        let e = compile(json!(["coalesce", key, ["case", test, ["get", "a"], ["get", "b"]], ["get", "c"]]));
        let f = feature(json!({"c":"unused"}));
        let ctx = EvalContext::new(&f);
        let Value::Formatted(v) = e.try_evaluate(&ctx).unwrap() else { unreachable!() };
        assert_eq!(v.sections[0].text, "");
        verify(&v, e.eval_tree(&ctx).unwrap());
    }

    #[test]
    fn concat_limits_and_error_paths_match_the_tree() {
        let e = compile(json!(["concat", ["get", "prefix"], "!", ["get", "name"]]));
        let f = feature(json!({"name":"x".repeat(MAX_BUILT_STRING)}));
        let ctx = EvalContext::new(&f);
        assert!(e.label.as_ref().unwrap().evaluate(&f.properties).is_none());
        assert_eq!(e.try_evaluate(&ctx).unwrap_err(), e.eval_tree(&ctx).unwrap_err());
        let get = compile(json!(["get", "name"]));
        let Value::Formatted(v) = get.evaluate(&ctx) else { unreachable!() };
        verify(&v, get.eval_tree(&ctx).unwrap());
        assert!(compile(json!(["get", ["to-string", ["get", "k"]]])).label.is_none());
        assert!(compile(json!(["format", ["get", "name"], {"font-scale": 2}])).label.is_none());
    }

    #[test]
    fn coalesce_case_format_and_replace_labels_match_tree() {
        let cases = [
            json!(["coalesce", ["get", "name_en"], ["get", "name"], ""]),
            json!(["coalesce", ["get", "name_en"], ["get", "name"], "Unknown"]),
            json!(["case", ["has", "name"], ["get", "name"], ""]),
            json!(["format", ["coalesce", ["get", "name_en"], ["get", "name"]], {}]),
            json!([
                "let",
                "n",
                ["coalesce", ["get", "name_en"], ["get", "name"], ""],
                [
                    "join",
                    [
                        "split",
                        ["join", ["split", ["join", ["split", ["to-string", ["var", "n"]], ";"], "\n"], " - "], "\n"],
                        "/"
                    ],
                    "\n"
                ]
            ]),
        ];
        for expr_json in cases {
            let e = compile(expr_json.clone());
            assert!(e.label.is_some(), "expected Label for {expr_json}");
            for data in [
                json!({}),
                json!({"name": "Main St", "class": "primary"}),
                json!({"name": "A;B - C/D", "class": "poi"}),
                json!({"name_en": null, "name": 42}),
            ] {
                for f in [feature(data.clone()), crate::compiler::checks::feature(data)] {
                    let ctx = EvalContext::new(&f);
                    let Value::Formatted(v) = e.try_evaluate(&ctx).unwrap() else { unreachable!() };
                    verify(&v, e.eval_tree(&ctx).unwrap());
                }
            }
        }
    }

    fn assert_same_eval(actual: crate::expr::EvalResult, expected: crate::expr::EvalResult) {
        match (actual, expected) {
            (Ok(a), Ok(b)) => assert!(a.structural_eq(&b), "{a:?} != {b:?}"),
            (Err(a), Err(b)) => assert_eq!(a, b),
            (a, b) => panic!("{a:?} != {b:?}"),
        }
    }

    fn normalized_names(choice: Json) -> Json {
        let name = json!(["coalesce", ["get", "local"], ["get", "name"]]);
        let parts = json!(["split", ["join", ["split", ["var", "name"], ";;"], "§"], ";"]);
        let selected =
            json!(["match", ["var", "choice"], -1, ["join", ["var", "parts"], " • "], ["at", 0, ["var", "parts"]]]);
        let result = json!(["join", ["split", ["var", "result"], "§"], ";"]);
        json!([
            "let",
            "name",
            name,
            "unused",
            ["get", "other"],
            ["let", "parts", parts, ["let", "choice", choice, ["let", "result", selected, result]]]
        ])
    }

    #[test]
    fn shared_split_in_a_constant_match_only_bypasses_unchanged_names() {
        let e = compile(normalized_names(json!(-1)));
        let plan = e.label.as_ref().unwrap();
        let mut scan = e.scan();
        for (data, fast) in [
            (json!({"local":"東京", "name":"Tokyo;江戸"}), true),
            (json!({"local":null, "name":"Straße"}), true),
            (json!({"name":""}), true),
            (json!({"name":"A;B"}), false),
            (json!({"name":"A;;B"}), false),
            (json!({"name":"A§B"}), false),
            (json!({"local":42, "name":"Tokyo"}), false),
            (json!({}), false),
            (json!({"name":"a".repeat(MAX_BUILT_STRING + 1)}), false),
        ] {
            for f in [feature(data.clone()), crate::compiler::checks::feature(data)] {
                let ctx = EvalContext::new(&f);
                assert_eq!(plan.evaluate(&f.properties).is_some(), fast);
                assert_same_eval(e.try_evaluate(&ctx), e.eval_tree(&ctx));
                assert_same_eval(scan.try_evaluate(&ctx), e.eval_tree(&ctx));
            }
        }
    }

    #[test]
    fn split_match_requires_a_known_normalization_path() {
        for choice in [json!(0), json!(["get", "index"])] {
            let e = compile(normalized_names(choice));
            assert!(e.label.is_none());
            let f = feature(json!({"name":"A;B", "index":0}));
            let ctx = EvalContext::new(&f);
            assert_same_eval(e.try_evaluate(&ctx), e.eval_tree(&ctx));
        }
    }

    #[test]
    fn split_preserves_string_assertion_fallbacks() {
        let e = compile(json!(["join", ["split", ["string", ["get", "name"], "unknown"], ";"], ", "]));
        let f = feature(json!({"name":42}));
        let ctx = EvalContext::new(&f);
        assert_same_eval(e.try_evaluate(&ctx), e.eval_tree(&ctx));
    }

    #[test]
    fn select_supports_global_geometry_compiled_tests_and_to_string_limits() {
        let state_expr = compile(json!([
            "match",
            ["global-state", "lang"],
            "en",
            ["match", ["geometry-type"], "Point", ["coalesce", ["coalesce", ["get", "a"], ["get", "b"]], "pt"], "other"],
            [
                "case",
                ["==", "hi", ["global-state", "mode"]],
                ["concat", ["concat", ["get", "a"], "-"], ["get", "b"]],
                ["==", ["number", ["get", "rank"]], 1],
                ["format", ["get", "a"], {"font-scale": 1.0}, "\n", {}, ["get", "b"], {"font-scale": 0.75}],
                ["get", "b"]
            ]
        ]));
        assert!(state_expr.label.is_some());
        for lang in [None, Some("en"), Some("ja")] {
            for mode in [None, Some("hi"), Some("lo")] {
                let mut st = serde_json::Map::new();
                if let Some(l) = lang {
                    st.insert("lang".into(), json!(l));
                }
                if let Some(m) = mode {
                    st.insert("mode".into(), json!(m));
                }
                let gs = crate::GlobalState::from_values(&Json::Object(st)).unwrap();
                for geom in [None, Some(crate::GeometryType::Point), Some(crate::GeometryType::LineString)] {
                    for data in [
                        json!({"a": "Alpha", "b": "Beta", "rank": 1}),
                        json!({"a": null, "b": "Beta", "rank": "bad"}),
                        json!({}),
                    ] {
                        let mut f = feature(data);
                        f.geometry_type = geom;
                        let ctx = EvalContext::new(&f).with_global_state(gs.clone());
                        assert_same_eval(state_expr.try_evaluate(&ctx), state_expr.eval_tree(&ctx));
                    }
                }
            }
        }

        // `to-string` around a selection preserves MAX_BUILT_STRING on leaves.
        let limited = compile(json!(["to-string", ["case", ["==", ["get", "k"], "big"], ["get", "v"], "ok"]]));
        assert!(limited.label.is_some());
        let ok_f = feature(json!({"k": "big", "v": 42}));
        assert_same_eval(limited.try_evaluate(&EvalContext::new(&ok_f)), limited.eval_tree(&EvalContext::new(&ok_f)));
        let big_f = feature(json!({"k": "big", "v": ["x".repeat(MAX_BUILT_STRING - 3)]}));
        let big_ctx = EvalContext::new(&big_f);
        assert_eq!(limited.try_evaluate(&big_ctx).unwrap_err(), limited.eval_tree(&big_ctx).unwrap_err());

        // Host callbacks (`is-supported-script`) inside `case` tests decline Label compilation
        // so a later leaf fallback can never replay the callback.
        let scripted =
            compile(json!(["case", ["is-supported-script", ["string", ["get", "s"]]], ["get", "s"], "fallback"]));
        assert!(scripted.label.is_none());
    }

    #[test]
    fn image_name_expr_and_name_eq_match_tree_and_errors() {
        let compile_img = |input: Json| compile_expression(&input, &json!({"type": "resolvedImage"}), None).unwrap();
        let big_match: Vec<Json> = {
            let mut v = vec![json!("match"), json!(["get", "cat"])];
            for i in 0..20 {
                v.push(json!(format!("c{i}")));
                v.push(json!(if i == 0 { "" } else { "icon" }));
            }
            v.push(json!("def"));
            v
        };
        let expr = compile_img(json!([
            "case",
            ["==", ["to-string", big_match], ""],
            ["image", ""],
            [
                "image",
                [
                    "concat",
                    ["step", ["zoom"], "lo-", 10, "hi-"],
                    [
                        "case",
                        ["==", ["get", "strict"], true],
                        ["string", ["get", "tag"]],
                        ["to-string", ["+", ["number", ["get", "n"], 0], 1]]
                    ],
                    "-",
                    ["match", ["get", "cat"], "c1", "one", "c2", "two", "rest"],
                    ["global-state", "suffix"]
                ]
            ]
        ]));
        assert!(expr.label.is_some());
        let gs = crate::GlobalState::from_values(&json!({"suffix": "-2x"})).unwrap();
        for zoom in [6.0, 12.0] {
            for data in [
                json!({"cat": "c0", "strict": false, "n": 3}),
                json!({"cat": "c1", "strict": true, "tag": "badge"}),
                json!({"cat": "c1", "strict": true, "tag": 99}),
                json!({"cat": "c2", "strict": false, "n": 4}),
                json!({"cat": "other", "strict": false, "tag": "x".repeat(MAX_BUILT_STRING)}),
            ] {
                let f = feature(data);
                let avail = ["hi-badge-one-2x".to_string(), "lo-5-two-2x".to_string()];
                let ctx = EvalContext::at_zoom(zoom)
                    .with_feature(&f)
                    .with_global_state(gs.clone())
                    .with_available_images(&avail);
                assert_same_eval(expr.try_evaluate(&ctx), expr.eval_tree(&ctx));
            }
        }
    }

    #[test]
    fn image_coalesce_never_replays_host_lookup_on_later_failure() {
        let expr = compile_expression(
            &json!([
                "coalesce",
                ["image", ["concat", "primary-", ["get", "a"]]],
                ["case", ["==", ["get", "skip"], true], ["image", ""], ["image", ["string", ["get", "b"]]]],
                ["case", ["==", ["get", "end_null"], true], ["image", ""], ["image", "fallback"]]
            ]),
            &json!({"type": "resolvedImage"}),
            None,
        )
        .unwrap();
        assert!(expr.label.is_some());

        // Case 1: first image is available -> short-circuits before checking/failing on second.
        let calls = core::sync::atomic::AtomicUsize::new(0);
        let lookup = |name: &str| {
            calls.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            name == "primary-ok"
        };
        let f = feature(json!({"a": "ok", "b": 123}));
        let ctx = EvalContext::new(&f).with_image_lookup(&lookup);
        let Value::ResolvedImage(img) = expr.try_evaluate(&ctx).unwrap() else { unreachable!() };
        assert_eq!(
            (img.name.as_str(), img.available, calls.load(core::sync::atomic::Ordering::Relaxed)),
            ("primary-ok", true, 1)
        );

        // Case 2: first unavailable, second throws an assertion error -> first lookup runs ONCE.
        calls.store(0, core::sync::atomic::Ordering::Relaxed);
        let lookup_none = |_name: &str| {
            calls.fetch_add(1, core::sync::atomic::Ordering::Relaxed);
            false
        };
        let f_err = feature(json!({"a": "miss", "b": 42}));
        let ctx_err = EvalContext::new(&f_err).with_image_lookup(&lookup_none);
        assert!(expr.try_evaluate(&ctx_err).is_err());
        assert_eq!(calls.load(core::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(
            expr.try_evaluate(&EvalContext::new(&f_err)).unwrap_err(),
            expr.eval_tree(&EvalContext::new(&f_err)).unwrap_err()
        );

        // Case 3: first unavailable, second empty (no lookup for ""), third unavailable -> returns first name.
        let seen = std::sync::Mutex::new(Vec::<String>::new());
        let record = |name: &str| {
            seen.lock().unwrap().push(name.to_string());
            false
        };
        let f_empty = feature(json!({"a": "first", "skip": true, "end_null": false}));
        let res = expr.try_evaluate(&EvalContext::new(&f_empty).with_image_lookup(&record)).unwrap();
        assert_eq!(seen.lock().unwrap().as_slice(), ["primary-first", "fallback"]);
        assert!(res.structural_eq(&Value::from("primary-first")));

        // Case 4: trailing empty image yields Value::Null even after an unavailable candidate.
        seen.lock().unwrap().clear();
        let f_null = feature(json!({"a": "first", "skip": true, "end_null": true}));
        let res = expr.try_evaluate(&EvalContext::new(&f_null).with_image_lookup(&record)).unwrap();
        assert_eq!(seen.lock().unwrap().as_slice(), ["primary-first"]);
        assert!(res.structural_eq(&Value::Null));

        // Case 5: explicit trailing empty image in coalesce yields Value::Null.
        let with_null = compile_expression(
            &json!(["coalesce", ["image", ["concat", "primary-", ["get", "a"]]], ["image", ""]]),
            &json!({"type": "resolvedImage"}),
            None,
        )
        .unwrap();
        assert!(with_null.label.is_some());
        seen.lock().unwrap().clear();
        let res = with_null.try_evaluate(&EvalContext::new(&f_null).with_image_lookup(&record)).unwrap();
        assert_eq!(seen.lock().unwrap().as_slice(), ["primary-first"]);
        assert!(res.structural_eq(&Value::Null));

        // Case 6: nested coalesce inside coalesce exercises recursive Label::eval inside ImageCoalesce.
        let nested = compile_expression(
            &json!([
                "coalesce",
                ["coalesce", ["image", ["concat", "p-", ["get", "a"]]], ["image", ""]],
                ["image", "q"]
            ]),
            &json!({"type": "resolvedImage"}),
            None,
        )
        .unwrap();
        assert!(nested.label.is_some());
        let avail = ["q".to_string()];
        let f_nest = feature(json!({"a": "miss"}));
        let ctx_nest = EvalContext::new(&f_nest).with_available_images(&avail);
        assert_same_eval(nested.try_evaluate(&ctx_nest), nested.eval_tree(&ctx_nest));
    }

    #[test]
    fn index_of_replace_guard_fast_path_and_fallbacks() {
        let hay = json!(["coalesce", ["get", "a"], ["get", "b"], ""]);
        let idx = json!(["index-of", " - ", hay]);
        let replace_first = json!([
            "case",
            ["!=", idx, -1],
            ["concat", ["slice", hay, 0, idx], "\n", ["slice", hay, ["+", idx, ["length", " - "]]]],
            hay
        ]);
        let wrapped = compile(json!([
            "step",
            ["zoom"],
            "",
            10,
            ["case", ["any", ["has", "a"], ["has", "b"]], replace_first, ["coalesce", ["get", "a"], ["get", "b"]]]
        ]));
        assert!(wrapped.label.is_some());
        let reversed = compile(json!(["case", ["!=", -1, ["index-of", "/", ["get", "a"]]], "replaced", ["get", "a"]]));
        assert!(reversed.label.is_some());
        // Mismatched haystack and fallback declines the guard.
        let mismatched = compile(json!(["case", ["!=", ["index-of", "/", ["get", "a"]], -1], "x", ["get", "b"]]));
        assert!(mismatched.label.is_none());

        for zoom in [8.0, 12.0] {
            for data in [
                json!({"a": "Plain"}),
                json!({"a": "Left - Right", "b": "Alt"}),
                json!({"a": null, "b": "Sub"}),
                json!({"a": 42}),
                json!({"a": true}),
                json!({"a": [" - "]}),
                json!({"a": "x/y"}),
                json!({}),
            ] {
                for f in [feature(data.clone()), crate::compiler::checks::feature(data)] {
                    let ctx = EvalContext::at_zoom(zoom).with_feature(&f);
                    assert_same_eval(wrapped.try_evaluate(&ctx), wrapped.eval_tree(&ctx));
                    assert_same_eval(reversed.try_evaluate(&ctx), reversed.eval_tree(&ctx));
                }
            }
        }
    }

    #[test]
    fn name_expr_compiled_programs_reversed_tests_and_no_feature_paths() {
        let compile_img = |input: Json| compile_expression(&input, &json!({"type": "resolvedImage"}), None).unwrap();
        // Compiled Choice sub-program inside NameExpr::Concat (`match` over `coalesce`).
        let with_choice = compile_img(json!([
            "image",
            [
                "concat",
                ["string", ["concat", "p-", ["to-string", ["concat", "q-"]]]],
                ["match", ["coalesce", ["get", "k"], "a"], "a", "x", "b", "y", "def"],
                "-",
                [
                    "case",
                    ["==", "yes", ["get", "flag"]],
                    "y",
                    ["==", ["global-state", "g"], "on"],
                    "g",
                    ["has", "h"],
                    "h",
                    ["==", "", ["to-string", ["match", ["get", "m"], "a", "", "x"]]],
                    "e",
                    "n"
                ]
            ]
        ]));
        assert!(with_choice.label.is_some());
        let gs = crate::GlobalState::from_values(&json!({"g": "on"})).unwrap();
        for data in [
            json!({"k": "v", "flag": "yes"}),
            json!({"k": "v", "flag": "no"}),
            json!({"k": 123, "h": 1}),
            json!({"m": "a"}),
            json!({"m": "b"}),
        ] {
            let f = feature(data);
            let ctx = EvalContext::new(&f).with_global_state(gs.clone());
            assert_same_eval(with_choice.try_evaluate(&ctx), with_choice.eval_tree(&ctx));
        }
        // Without a feature, feature-reading NameExpr / Program falls back cleanly.
        let no_feat = EvalContext::default().with_global_state(gs);
        assert_same_eval(with_choice.try_evaluate(&no_feat), with_choice.eval_tree(&no_feat));

        // Passing a ResolvedImage into concat declines Label compilation.
        let img_in_concat = compile_img(json!(["image", ["concat", ["image", "a"], "-b"]]));
        assert!(img_in_concat.label.is_none());

        // Global-state equality in Label::Select without a feature.
        let global_label = compile(json!(["case", ["==", ["global-state", "mode"], "hi"], "Hi", "Lo"]));
        assert!(global_label.label.is_some());
        let g_ctx =
            EvalContext::default().with_global_state(crate::GlobalState::from_values(&json!({"mode": "hi"})).unwrap());
        assert_same_eval(global_label.try_evaluate(&g_ctx), global_label.eval_tree(&g_ctx));

        // Leading `get` before `ConditionalKeys` case.
        let cond_leading = compile(json!([
            "coalesce",
            ["get", "first"],
            ["get", ["case", ["==", ["get", "kind"], "a"], "k1", "k2"]],
            ["case", ["==", ["get", "kind"], "a"], ["get", "f1"], ["get", "f2"]]
        ]));
        assert!(cond_leading.label.is_some());
        for data in [
            json!({"first": "top", "kind": "a", "k1": "no"}),
            json!({"kind": "a", "k1": "hit"}),
            json!({"kind": "b", "f2": "fb"}),
            json!({}),
        ] {
            let f = feature(data);
            let ctx = EvalContext::new(&f);
            assert_same_eval(cond_leading.try_evaluate(&ctx), cond_leading.eval_tree(&ctx));
        }
    }
}
