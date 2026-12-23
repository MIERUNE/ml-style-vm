//! Labels and image names built from feature properties. Unsupported formatting and inputs
//! with special coercion rules fall back to the tree.
use super::{CmpOp, Expr, Node, Type, Value};
use crate::value::Formatted;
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
    Select(Vec<Label>),
    Image(Vec<NamePart>),
}

#[derive(Debug)]
pub(crate) enum NamePart {
    Literal(Arc<str>),
    Property(Arc<str>),
    Global(String),
}

impl NamePart {
    fn compile(arg: &Expr) -> Option<Self> {
        let arg = match &arg.node {
            Node::Coercion { args, .. } if arg.ty == Type::String && args.len() == 1 => &args[0],
            _ => arg,
        };
        match &arg.node {
            Node::Literal(Value::String(s)) => Some(Self::Literal(s.clone())),
            Node::GlobalState(key) => Some(Self::Global(key.clone())),
            _ => property(arg, "get").map(Self::Property),
        }
    }

    pub(super) fn resolve(parts: &[Self], ctx: &crate::EvalContext) -> Option<Value> {
        let mut name = String::new();
        let globals = ctx.globals();
        for part in parts {
            let value = match part {
                Self::Literal(s) => PropertyRef::String(crate::PropertyString::Shared(s)),
                Self::Property(key) => ctx.properties()?.get(key).unwrap_or(PropertyRef::Null),
                Self::Global(key) => PropertyRef::from(globals.lookup_state(key, globals.state_defaults.as_deref())),
            };
            value.try_append_text(&mut name, MAX_BUILT_STRING)?;
        }
        // The host can observe this lookup. All fallible work must precede it.
        Some(ctx.resolve_image(name))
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

#[derive(Debug)]
enum Text {
    Literal(Arc<str>),
    Property(Arc<str>),
    StringProperty(Arc<str>),
    First(Vec<Arc<str>>, Option<Arc<str>>, bool),
    Conditional(Box<ConditionalKeys>),
    Concat(Vec<Part>),
}

/// Two ordered property lists selected by one shared string comparison.
#[derive(Debug)]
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

fn peel_delims<'a>(mut e: &'a Expr, delims: &mut Vec<Arc<str>>) -> Option<&'a Expr> {
    while let Node::Compound { name: "join", args, .. } = &unwrap_single_use(e).node {
        let [split_expr, sep_expr] = args.as_ref() else { return None };
        literal_string(sep_expr)?;
        let (split_args, _) = crate::compound::split_call(unwrap_single_use(split_expr))?;
        let [text_expr, delim_expr] = split_args else { return None };
        let from = literal_string(delim_expr)?;
        if from.is_empty() || delims.len() >= 8 {
            return None;
        }
        delims.push(from.clone());
        e = text_expr;
    }
    Some(e)
}

fn literal_string(e: &Expr) -> Option<&Arc<str>> {
    let Node::Literal(Value::String(s)) = &e.node else { return None };
    Some(s)
}

fn equality(e: &Expr) -> Option<(Arc<str>, Arc<str>)> {
    let Node::Comparison { op: CmpOp::Eq, lhs, rhs, collator: None, .. } = &e.node else { return None };
    Some((property(lhs, "get")?, literal_string(rhs)?.clone()))
}

impl ConditionalKeys {
    fn compile(args: &[Expr]) -> Option<Self> {
        let [first, rest @ ..] = args else { return None };
        let input = property_key(first, "get")?;
        let Node::Case { branches, otherwise } = &input.node else { return None };
        let [(test, value)] = branches.as_slice() else { return None };
        let (key, expected) = equality(test)?;
        let mut yes = vec![literal_string(value)?.clone()];
        let mut no = vec![literal_string(otherwise)?.clone()];
        for (i, fallback) in rest.iter().enumerate() {
            if let Node::Case { branches, otherwise } = &fallback.node {
                let [(test, value)] = branches.as_slice() else { return None };
                let (k, v) = equality(test)?;
                if k != key || v != expected {
                    return None;
                }
                let last = i + 1 == rest.len();
                append_keys(value, last, &mut yes)?;
                append_keys(otherwise, last, &mut no)?;
            } else {
                let k = property(fallback, "get")?;
                yes.push(k.clone());
                no.push(k);
            }
        }
        Some(Self { key, expected, yes, no })
    }
}

// Formatting a missing value yields an empty label, which stops coalesce.
// Only a terminal conversion can be moved after the property lookups.
fn append_keys(mut e: &Expr, last: bool, keys: &mut Vec<Arc<str>>) -> Option<()> {
    if last
        && e.ty == Type::Formatted
        && let Node::Coercion { args, .. } = &e.node
    {
        let [input] = args.as_slice() else { return None };
        e = input;
    }
    if let Node::Coalesce(args) = &e.node {
        for arg in args {
            keys.push(property(arg, "get")?);
        }
    } else {
        keys.push(property(e, "get")?);
    }
    Some(())
}

#[derive(Debug)]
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

impl Label {
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(crate) fn build(e: &Expr) -> Option<Arc<Self>> {
        if !matches!(e.ty, Type::Formatted | Type::ResolvedImage)
            || super::mode() == 0
            || matches!(e.node, Node::Literal(_))
        {
            return None;
        }
        let plan = Self::compile(e, 0)?;
        super::count(1);
        Some(Arc::new(plan))
    }

    fn compile(e: &Expr, depth: usize) -> Option<Self> {
        if depth > 8 {
            return None;
        }
        let next = |arm: &Expr| Self::compile(arm, depth + 1);
        // Keep the original expression's typed table and stop labels. The
        // compiled children follow the same order, with the fallback last.
        let children = match &e.node {
            Node::Match { input, outputs, otherwise, .. } if property(input, "get").is_some() => {
                outputs.iter().chain(core::iter::once(otherwise.as_ref())).map(next).collect::<Option<Vec<_>>>()?
            }
            Node::Step { input, outputs, .. } if input.compound_name() == Some("zoom") => {
                outputs.iter().map(next).collect::<Option<Vec<_>>>()?
            }
            Node::Case { branches, otherwise } if branches.iter().all(|(test, _)| property(test, "has").is_some()) => {
                if e.ty == Type::Formatted
                    && let Some(single) = Single::build(e)
                {
                    return Some(Self::Single(single));
                }
                branches
                    .iter()
                    .map(|(_, arm)| arm)
                    .chain(core::iter::once(otherwise.as_ref()))
                    .map(next)
                    .collect::<Option<Vec<_>>>()?
            }
            Node::Image(name) => {
                let parts = match &name.node {
                    Node::Compound { name: "concat", args, .. } => {
                        args.iter().map(NamePart::compile).collect::<Option<Vec<_>>>()?
                    }
                    Node::Literal(Value::String(s)) => alloc::vec![NamePart::Literal(s.clone())],
                    _ => return None,
                };
                return Some(Self::Image(parts));
            }
            _ if e.ty == Type::ResolvedImage => return None,
            _ => return Self::leaf(e),
        };
        Some(Self::Select(children))
    }

    pub(super) fn select<'a>(&'a self, mut e: &Expr, props: &Properties, zoom: f64) -> Option<&'a Self> {
        let mut plan = self;
        while let Self::Select(children) = plan {
            let (index, child) = match &e.node {
                Node::Match { input, cases, outputs, otherwise } => {
                    let key = literal_string(property_key(input, "get")?)?;
                    let i = props.get(key).and_then(|v| cases.find(v)).unwrap_or(outputs.len());
                    (i, outputs.get(i).unwrap_or(otherwise))
                }
                Node::Step { labels, outputs, .. } if !zoom.is_nan() => {
                    let i = labels.partition_point(|&stop| stop <= zoom).saturating_sub(1);
                    (i, outputs.get(i)?)
                }
                Node::Case { branches, otherwise } => {
                    let mut selected = (branches.len(), otherwise.as_ref());
                    for (i, (test, arm)) in branches.iter().enumerate() {
                        if props.contains_key(literal_string(property_key(test, "has")?)?) {
                            selected = (i, arm);
                            break;
                        }
                    }
                    selected
                }
                _ => return None,
            };
            plan = children.get(index)?;
            e = child;
        }
        Some(plan)
    }

    fn leaf(e: &Expr) -> Option<Self> {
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

    pub(super) fn evaluate(&self, props: &Properties) -> Option<Arc<Formatted>> {
        match self {
            Self::Select(_) | Self::Image(_) => None,
            Self::Single(single) => single.evaluate(props),
            Self::Sections(parts) => sections::evaluate(parts, props),
        }
    }
}

impl Single {
    fn build(e: &Expr) -> Option<Self> {
        let mut branches = Vec::new();
        let mut delims = Vec::new();
        let otherwise = match &e.node {
            Node::Case { branches: tests, otherwise } => {
                for (test, output) in tests {
                    let key = property(test, "has")?;
                    let text = Text::compile(output, Some(&key))?;
                    branches.push((key, text));
                }
                Text::compile(otherwise, None)?
            }
            Node::Coercion { args, .. } => {
                let [inner] = args.as_slice() else { return None };
                let inner = peel_delims(inner, &mut delims)?;
                Text::compile_input(inner, None)?
            }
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
                Some(PropertyRef::Other(Value::ResolvedImage(_))) => return None,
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
                Self::compile_input(input, tested)
            }
            Node::Format(sections) => {
                let [s] = sections.as_slice() else { return None };
                if s.scale.is_some() || s.font.is_some() || s.text_color.is_some() || s.vertical_align.is_some() {
                    return None;
                }
                Self::compile_input(&s.content, tested)
            }
            _ => None,
        }
    }

    fn compile_input(mut input: &Expr, tested: Option<&Arc<str>>) -> Option<Self> {
        input = unwrap_single_use(input);
        let mut limit = false;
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
                let mut keys = Vec::with_capacity(args.len());
                let mut fallback = None;
                for arg in args {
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
                let parts = args
                    .iter()
                    .map(|arg| match &arg.node {
                        Node::Literal(Value::String(s)) => Some(Part::Literal(s.clone())),
                        _ => property(arg, "get")
                            .map(|k| if Some(&k) == tested { Part::Tested } else { Part::Property(k) }),
                    })
                    .collect::<Option<_>>()?;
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

    variants!(NamePart {
        0 => Literal(a),
        1 => Property(a),
        2 => Global(a),
    });

    variants!(Label {
        0 => Single(a),
        1 => Sections(a),
        2 => Select(a),
        3 => Image(a),
    });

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
        let e = compile(json!(["coalesce", key, ["case", test, ["get", "a"], ["get", "b"]], ["get", "c"]]));
        assert!(e.label.is_none());
        let f = feature(json!({"c":"unused"}));
        let ctx = EvalContext::new(&f);
        let Value::Formatted(v) = e.eval_tree(&ctx).unwrap() else { unreachable!() };
        assert_eq!(v.sections[0].text, "");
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
}
