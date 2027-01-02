//! Parse and type-check expressions, check zoom curves and prepare defaults.
use super::*;
use alloc::string::String;
use alloc::vec::Vec;

pub(crate) fn expected_type(spec: &Spec<'_>) -> Option<Type> {
    let base = |t: &str| -> Option<Type> {
        Some(match t {
            "color" => Type::Color,
            "string" | "enum" => Type::String,
            "number" => Type::Number,
            "boolean" => Type::Boolean,
            "formatted" => Type::Formatted,
            "padding" => Type::Padding,
            "numberArray" => Type::NumberArray,
            "colorArray" => Type::ColorArray,
            "projectionDefinition" => Type::ProjectionDefinition,
            "resolvedImage" => Type::ResolvedImage,
            "variableAnchorOffsetCollection" => Type::VariableAnchorOffsetCollection,
            _ => return None,
        })
    };
    match spec.ty {
        "array" => Some(Type::array(base(spec.item).unwrap_or(Type::Value), spec.length)),
        t => base(t),
    }
}

pub(crate) fn spec_default(spec: &Spec<'_>) -> Value {
    let d = spec.default_json().unwrap_or(&J::Null);
    match spec.ty {
        "color" if d.is_object() => Value::color(color::Color::TRANSPARENT),
        "variableAnchorOffsetCollection" => {
            expr::convert_property_array(spec.ty, &Value::from_json(d)).unwrap_or(Value::Null)
        }
        _ => decode_property_value(d, spec.ty).unwrap_or(Value::Null),
    }
}

// Legacy stop outputs and spec defaults share these conversions.
pub(crate) fn decode_property_value(json: &J, ty: &str) -> Option<Value> {
    match ty {
        "color" => color::Color::parse(json.as_str()?).map(Value::color),
        "padding" | "numberArray" | "colorArray" => expr::convert_property_array(ty, &Value::from_json(json)),
        _ => Some(Value::from_json(json)),
    }
}

#[derive(Clone, Copy)]
enum ZoomCurve<'a> {
    None,
    Found(&'a Expr),
    Error(&'static str),
}

pub(crate) const ZOOM_CURVE_ERROR: &str =
    "\"zoom\" expression may only be used as input to a top-level \"step\" or \"interpolate\" expression.";

impl ZoomCurve<'_> {
    // Match upstream traversal order: later errors and curves can replace a diagnostic.
    fn check_nested(&mut self, child: ZoomCurve<'_>) {
        match child {
            ZoomCurve::None => {}
            ZoomCurve::Error(message) => *self = Self::Error(message),
            ZoomCurve::Found(found) => match self {
                Self::None => *self = Self::Error(ZOOM_CURVE_ERROR),
                // Revisiting the curve already chosen by let or coalesce is not a conflict.
                Self::Found(current) if core::ptr::eq(*current, found) => {}
                // Upstream reports a second curve even after an earlier sibling failed.
                Self::Found(_) | Self::Error(_) => {
                    *self = Self::Error(
                        "Only one zoom-based \"step\" or \"interpolate\" subexpression may be used in an expression.",
                    );
                }
            },
        }
    }
}

fn find_zoom_curve(expr: &Expr) -> ZoomCurve<'_> {
    // A let result and the first curve in coalesce can supply the outer
    // curve. Visit those subtrees once, retaining their diagnostic priority.
    match &expr.node {
        Node::Let { result, bindings } => {
            let own = find_zoom_curve(result);
            let mut curve = own;
            if !matches!(curve, ZoomCurve::Error(_)) {
                for binding in bindings {
                    curve.check_nested(find_zoom_curve(&binding.expression));
                }
                // Upstream visits the result again after the bindings.
                curve.check_nested(own);
            }
            curve
        }
        Node::Coalesce(args) => {
            let mut children = args.iter().map(find_zoom_curve);
            let mut curve = children.find(|child| !matches!(child, ZoomCurve::None)).unwrap_or(ZoomCurve::None);
            if matches!(curve, ZoomCurve::Found(_)) {
                for child in children {
                    curve.check_nested(child);
                }
            }
            curve
        }
        _ => {
            let mut curve = match &expr.node {
                Node::Step { input, .. } if input.compound_name() == Some("zoom") => ZoomCurve::Found(expr),
                Node::Interpolate(n) if n.input.compound_name() == Some("zoom") => ZoomCurve::Found(expr),
                _ => ZoomCurve::None,
            };
            expr.each_child(|child| curve.check_nested(find_zoom_curve(child)));
            curve
        }
    }
}

/// Compile an expression or legacy function from JSON text with a stack-safe nesting check.
///
/// Rejects JSON nested deeper than 127 containers before invoking `serde_json`, preventing stack
/// overflows on untrusted input in low-stack environments such as `wasm32`.
///
/// Pass a [`GlobalState`] to bind a snapshot or `None` to read the evaluation context.
pub fn compile_property_expression_str(
    json: &str,
    spec: &J,
    global_state: Option<&GlobalState>,
) -> Result<Expression, ParseErrors> {
    let input = parse_expression_json(json)?;
    compile_property_expression(&input, spec, global_state)
}

/// Compile an expression or legacy function against a property's JSON declaration.
///
/// A non-null `spec.default` must be a valid fallback for the declared type.
/// Errors in the fallback have a path starting with `default`.
///
/// Legacy functions follow MapLibre conversion rules, including first-wins
/// duplicate thresholds. Use [`convert_function`] to reject conflicting outputs,
/// or [`style::Style`] to evaluate the original curves directly.
///
/// Pass a [`GlobalState`] to bind a snapshot or `None` to read the evaluation context.
pub fn compile_property_expression(
    input: &J,
    spec: &J,
    global_state: Option<&GlobalState>,
) -> Result<Expression, ParseErrors> {
    create(input, spec, global_state.map(|s| s.0.clone()), true).map_err(Into::into)
}

/// Compile an expression or legacy function from JSON text with a stack-safe nesting check.
///
/// Rejects JSON nested deeper than 127 containers before invoking `serde_json`, preventing stack
/// overflows on untrusted input in low-stack environments such as `wasm32`.
///
/// Pass a [`GlobalState`] to bind a snapshot or `None` to read the evaluation context.
pub fn compile_expression_str(
    json: &str,
    spec: &J,
    global_state: Option<&GlobalState>,
) -> Result<Expression, ParseErrors> {
    let input = parse_expression_json(json)?;
    compile_expression(&input, spec, global_state)
}

/// Compile against a result type without applying the property-specific camera restrictions.
/// The same fallback checks apply as in [`compile_property_expression`].
/// Legacy functions use the same conversion rules as [`compile_property_expression`].
///
/// Pass a [`GlobalState`] to bind a snapshot or `None` to read the evaluation context.
pub fn compile_expression(input: &J, spec: &J, global_state: Option<&GlobalState>) -> Result<Expression, ParseErrors> {
    create(input, spec, global_state.map(|s| s.0.clone()), false).map_err(Into::into)
}

/// Compile a boolean expression from JSON text without translating legacy filter syntax,
/// rejecting nesting deeper than 127 containers before invoking `serde_json`.
///
/// Pass a [`GlobalState`] to bind a snapshot or `None` to read the evaluation context.
pub fn compile_filter_expression_str(
    json: &str,
    global_state: Option<&GlobalState>,
) -> Result<Expression, ParseErrors> {
    let input = parse_expression_json(json)?;
    compile_filter_expression(&input, global_state)
}

/// Compile a boolean expression without translating legacy filter syntax.
/// Use [`compile_filter`] for a layer's `filter` field. The same JSON can have
/// different meanings under the two syntaxes.
///
/// A filter may read `zoom` anywhere. Standalone filters can also read `pitch`,
/// `bearing` and `distance-from-camera`. [`style::StyleCompiler`] restricts those to symbol filters.
///
/// ```
/// use ml_style_vm::{EvalContext, Feature, compile_filter, compile_filter_expression};
/// use serde_json::json;
///
/// let feature = Feature::default();
/// let ctx = EvalContext::new(&feature);
/// let input = json!(["==", "class", "class"]);
/// // Legacy syntax reads the missing property named "class".
/// assert!(!compile_filter(&input, None)?.evaluate(&ctx).is_truthy());
/// // Expression syntax compares two identical string literals.
/// assert!(compile_filter_expression(&input, None)?.evaluate(&ctx).is_truthy());
/// # Ok::<(), ml_style_vm::ParseErrors>(())
/// ```
///
/// Pass a [`GlobalState`] to bind a snapshot or `None` to read the evaluation context.
pub fn compile_filter_expression(input: &J, global_state: Option<&GlobalState>) -> Result<Expression, ParseErrors> {
    create_filter_with_state(input, global_state.map(|s| s.0.clone())).map_err(Into::into)
}

pub(crate) fn create_filter_with_state(
    input: &J,
    global_state: Option<Arc<Object>>,
) -> Result<Expression, Vec<ParseError>> {
    static SPEC: crate::sync::LazyLock<J> = crate::sync::LazyLock::new(|| {
        serde_json::json!({
            "type": "boolean",
            "default": false,
            "property-type": "data-driven",
            "expression": {"interpolated": false, "parameters": ["zoom", "feature"]}
        })
    });
    static FILTER: crate::sync::LazyLock<Spec<'static>> = crate::sync::LazyLock::new(|| Spec::from_json(&SPEC));
    if convert::is_function(input) {
        return create(input, &SPEC, global_state, false);
    }
    compile_with_spec(input, &FILTER, global_state, false)
}

pub(crate) fn state_from_json(global_state: Option<&J>) -> Option<Arc<Object>> {
    global_state.map(|g| match Value::from_json(g) {
        Value::Object(o) => o,
        _ => Default::default(),
    })
}

pub(crate) fn create(
    input: &J,
    spec: &J,
    global_state: Option<Arc<Object>>,
    property: bool,
) -> Result<Expression, Vec<ParseError>> {
    // Check caller data before legacy conversion can copy a default into a branch.
    let default = spec.get("default").filter(|v| !v.is_null());
    if let Some(value) = default {
        parse::check_literal(value).map_err(|mut error| {
            error.path.insert_str(0, "default");
            vec![error]
        })?;
    }
    let declaration = Spec::from_json(spec);
    let fallback = spec_default(&declaration);
    if let Some(raw) = default {
        check_default(&declaration, spec, raw, &fallback)?;
    }
    let converted;
    let input = if convert::is_function(input) {
        converted = convert::lower_function(input, spec, convert::DuplicateStops::MapLibre)?;
        &converted
    } else {
        input
    };
    check_expression_depth(input)?;
    compile_with_default(input, &declaration, global_state, property, fallback)
}

// Inspect the actual fallback, before evaluate() can substitute it for an error.
fn check_default(spec: &Spec, json: &J, raw: &J, value: &Value) -> Result<(), Vec<ParseError>> {
    let valid = match spec.ty {
        "enum" => raw.as_str().is_some_and(|s| spec.enum_values().contains(s)),
        "formatted" | "resolvedImage" => raw.is_string(),
        "projectionDefinition" => expr::valid_projection(value),
        // The heatmap-color reference supplies a ramp rather than a literal color.
        "color" if raw.is_object() => convert::convert_function(raw, json).is_ok(),
        "color" if is_expression(raw) => {
            let errors = core::cell::RefCell::new(Vec::new());
            ParseCtx::new(Some(Type::Color), &errors).parse_expression(raw, None).is_some()
        }
        "color" => raw.is_string() && matches!(value, Value::Color(_)),
        _ => expected_type(spec).is_none_or(|ty| types::is_subtype(&ty, &value.type_of())),
    };
    if !valid {
        return Err(vec![ParseError {
            path: "default".into(),
            message: format!("Expected a valid default for type {}.", spec.ty),
        }]);
    }
    let check = |item: &J, index: Option<usize>| {
        if let Some(n) = item.as_f64()
            && let Some((field, limit)) = crate::spec::violated_limit(json, n)
        {
            return Err(vec![ParseError {
                path: index.map_or_else(|| "default".into(), |i| format!("default[{i}]")),
                message: format!("{n} violates the {field} of {limit}."),
            }]);
        }
        Ok(())
    };
    if let Some(items) = raw.as_array() {
        for (i, item) in items.iter().enumerate() {
            check(item, Some(i))?;
        }
    } else {
        check(raw, None)?;
    }
    Ok(())
}

pub(crate) const CAMERA_FILTER_ERROR: &str =
    r#""pitch", "bearing" and "distance-from-camera" expressions are only supported in symbol layer filters."#;

// Check the borrowed JSON before the recursive parser builds a tree. Count
// containers inside literals too, since converting their values also recurses.
pub(crate) fn check_expression_depth(input: &J) -> Result<(), Vec<ParseError>> {
    check_depth(input, 0)
}

pub(crate) const MAX_JSON_DEPTH: usize = 128;
// `serde_json`'s default recursion limit rejects leaf values inside 128 nested containers,
// so text entry points enforce 127 nested containers before deserializing.
const MAX_JSON_TEXT_DEPTH: usize = MAX_JSON_DEPTH - 1;

pub(crate) fn parse_expression_json(text: &str) -> Result<J, ParseErrors> {
    parse_json_str(text, None).map_err(|message| vec![ParseError { path: String::new(), message }].into())
}

// Iterative O(1)-stack pre-scan enforcing the text nesting limit before `serde_json::from_str`
// recurses or constructs a nested `Value` tree whose `Drop` could overflow small stacks.
pub(crate) fn parse_json_str(text: &str, max_values: Option<usize>) -> Result<J, String> {
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    let mut remaining = max_values.unwrap_or(usize::MAX);
    let mut at_entry = true;
    for &byte in text.as_bytes() {
        if in_string {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                in_string = false;
            }
            continue;
        }
        // Count the root and one value per array element or object member.
        // Charge a member at its key, including duplicates, before serde can
        // allocate its value. Empty containers have no entries.
        if let Some(limit) = max_values
            && at_entry
            && !matches!(byte, b' ' | b'\n' | b'\r' | b'\t')
        {
            if !matches!(byte, b']' | b'}') {
                remaining =
                    remaining.checked_sub(1).ok_or_else(|| format!("JSON exceeds the limit of {limit} values."))?;
            }
            at_entry = false;
        }
        match byte {
            b'"' => in_string = true,
            b'[' | b'{' => {
                at_entry = true;
                depth += 1;
                if depth > MAX_JSON_TEXT_DEPTH {
                    return Err(format!(
                        "JSON exceeds ml-style-vm's limit of {MAX_JSON_TEXT_DEPTH} levels of nesting."
                    ));
                }
            }
            b',' => at_entry = true,
            b']' | b'}' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    serde_json::from_str(text).map_err(|error| format!("Invalid JSON: {error}"))
}

/// Whether `input` stays within the nesting limit below `enclosing` containers.
pub(crate) fn fits_depth(input: &J, enclosing: usize) -> bool {
    fn within(value: &J, remaining: usize) -> bool {
        match value {
            J::Array(a) => remaining > 0 && a.iter().all(|v| within(v, remaining - 1)),
            J::Object(o) => remaining > 0 && o.values().all(|v| within(v, remaining - 1)),
            _ => true,
        }
    }
    within(input, MAX_JSON_DEPTH - enclosing)
}

pub(crate) fn check_depth(input: &J, enclosing: usize) -> Result<(), Vec<ParseError>> {
    // Format the message before creating the empty path. This avoids String cleanup
    // if formatting unwinds and keeps the successful depth check cheap to inline.
    if fits_depth(input, enclosing) {
        Ok(())
    } else {
        Err(vec![ParseError {
            message: format!(
                "Expression exceeds ml-style-vm's limit of {MAX_JSON_DEPTH} levels of nesting. \
                 Flatten nested \"all\" or \"any\" expressions of the same kind, or simplify nested literal values."
            ),
            path: String::new(),
        }])
    }
}

pub(crate) fn compile_with_spec(
    input: &J,
    spec: &Spec<'_>,
    global_state: Option<Arc<Object>>,
    property: bool,
) -> Result<Expression, Vec<ParseError>> {
    check_expression_depth(input)?;
    compile_bounded(input, spec, global_state, property)
}

/// Compile an expression whose nesting depth the caller has already checked.
pub(crate) fn compile_bounded(
    input: &J,
    spec: &Spec<'_>,
    global_state: Option<Arc<Object>>,
    property: bool,
) -> Result<Expression, Vec<ParseError>> {
    compile_with_default(input, spec, global_state, property, spec_default(spec))
}

// The parser recurses, so callers check the depth of `input` first.
fn compile_with_default(
    input: &J,
    spec: &Spec<'_>,
    global_state: Option<Arc<Object>>,
    property: bool,
    default: Value,
) -> Result<Expression, Vec<ParseError>> {
    debug_assert!(fits_depth(input, 0));
    let errors = core::cell::RefCell::new(Vec::new());
    let ctx = ParseCtx::new(expected_type(spec), &errors);
    let ann = (spec.ty == "string").then_some(Annotation::Coerce);
    let Some(parsed) = ctx.parse_expression(input, ann) else {
        return Err(errors.into_inner());
    };
    let error = |m: &str| Err(vec![ParseError { path: String::new(), message: m.into() }]);

    let dependencies::InputAnalysis { mut dependencies, single_zoom_read } =
        dependencies::InputAnalysis::collect(&parsed);
    // Reused expressions must not keep an unrelated revision's state alive.
    let global_state = global_state.filter(|_| dependencies.contains(Dependencies::GLOBAL_STATE));
    if global_state.is_some() {
        dependencies = dependencies.without_global_state();
    }
    if property && dependencies.intersects(Dependencies::CAMERA_FILTER_INPUTS) {
        return error(CAMERA_FILTER_ERROR);
    }
    let feature_constant = dependencies.feature_constant();
    let zoom_constant = !dependencies.contains(Dependencies::ZOOM);
    if property && !feature_constant && !spec.data_driven {
        return error(
            "This property cannot depend on feature data. Remove references to feature attributes, ID, geometry or state.",
        );
    }
    if property && !zoom_constant && !spec.zoom {
        return error("This property cannot vary with zoom. Remove the 'zoom' expression.");
    }
    let (zoom_stops, interpolation) = if !property || zoom_constant {
        (vec![], None)
    } else {
        match find_zoom_curve(&parsed) {
            ZoomCurve::Error(m) => return error(m),
            ZoomCurve::None => return error(ZOOM_CURVE_ERROR),
            ZoomCurve::Found(curve) => match &curve.node {
                Node::Interpolate(n) => {
                    let (labels, interpolation) = (&n.labels, &n.interpolation);
                    if !spec.interpolated {
                        return error(
                            "This property does not support interpolation. Use 'step' to change its value at zoom stops.",
                        );
                    }
                    (labels.clone(), Some(*interpolation))
                }
                Node::Step { labels, .. } => (labels.clone(), None),
                _ => unreachable!(),
            },
        }
    };
    let kind = match (feature_constant, zoom_constant) {
        (true, true) => Kind::Constant,
        (false, true) => Kind::Source,
        (true, false) => Kind::Camera,
        (false, false) => Kind::Composite,
    };
    let enum_values = (property && spec.ty == "enum").then(|| spec.enum_values());
    let compiled = compiler::Program::build(&parsed, global_state.as_ref());
    let expression = Expression {
        zoom_programs: Default::default(),
        label: if compiled.is_none() { compiler::label::Label::build(&parsed, global_state.as_ref()) } else { None },
        compiled,
        expr: parsed,
        dependencies,
        single_zoom_read,
        kind,
        zoom_stops,
        interpolation,
        default,
        enum_values,
        global_state,
        dynamic_defaults: None,
    };
    Ok(expression)
}

/// Recognize arrays beginning with a registered expression operator.
pub fn is_expression(v: &J) -> bool {
    v.as_array().and_then(|a| a.first()).and_then(J::as_str).is_some_and(parse::is_expression_name)
}
