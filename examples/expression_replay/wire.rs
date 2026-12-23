//! JSONL adapter for raw expression evaluation. Keep tags in sync with oracle.mjs.
//!
//! The optional `mode` selects what `expression` holds:
//! - absent or `"expression"`: an expression compiled with `compile_expression`;
//! - `"filter"`: a layer filter in either syntax, compiled with `compile_filter`
//!   and evaluated with the filter's default `false` for runtime errors;
//! - `"function"`: a property value (usually a legacy function) for
//!   `layerType` and `property` (`paint.<name>` or `layout.<name>`), loaded in a
//!   one-layer style and evaluated with `PropertyValue::try_evaluate`;
//! - `"function-convert"`: the same value compiled with `compile_property_expression`.
use ml_style_vm::{
    EvalContext, Expression, Feature, GeometryType, GlobalState, Object, Properties, Value,
    color::Color,
    compile_expression, compile_filter, compile_property_expression,
    style::{Severity, StyleCompiler},
};
use serde_json::{Value as J, json};
use std::sync::Arc;

fn number(n: f64) -> J {
    if n.is_nan() {
        json!({"t":"nan"})
    } else if n == f64::INFINITY {
        json!({"t":"inf"})
    } else if n == f64::NEG_INFINITY {
        json!({"t":"-inf"})
    } else if n == 0. && n.is_sign_negative() {
        json!({"t":"-0"})
    } else {
        json!({"t":"num","v":n})
    }
}

fn color(c: &Color) -> J {
    let [r, g, b, a] = c.premultiplied_rgba().map(number);
    json!({"t":"color","r":r,"g":g,"b":b,"a":a,"rgba":c.rgba().map(number)})
}

pub(super) fn encode(value: &Value) -> J {
    match value {
        Value::Null => json!({"t":"null"}),
        Value::Bool(v) => json!({"t":"bool","v":v}),
        Value::Number(n) => number(*n),
        Value::String(v) => json!({"t":"str","v":v.as_ref()}),
        Value::Color(c) => color(c),
        Value::ResolvedImage(i) => json!({"t":"image","name":i.name,"available":i.available}),
        Value::Padding(a) => json!({"t":"padding","v":a.map(number)}),
        Value::ProjectionDefinition(p) => {
            json!({"t":"projection","from":p.from,"to":p.to,"transition":number(p.transition)})
        }
        Value::NumberArray(a) => json!({"t":"numberArray","v":a.iter().copied().map(number).collect::<Vec<_>>()}),
        Value::ColorArray(a) => json!({"t":"colorArray","v":a.iter().map(color).collect::<Vec<_>>()}),
        Value::VariableAnchorOffsetCollection(a) => json!({"t":"anchors","v":a.iter().map(encode).collect::<Vec<_>>()}),
        Value::Array(a) => json!({"t":"array","v":a.iter().map(encode).collect::<Vec<_>>()}),
        Value::Object(o) => {
            json!({"t":"object","entries":o.iter().map(|(k,v)| (k.as_ref(),encode(v))).collect::<Vec<_>>()})
        }
        Value::Formatted(f) => {
            let sections = f.sections.iter().map(|s| json!({
                "text":s.text,"image":s.image.as_ref().map(|i|json!({"name":i.name,"available":i.available})),
                "scale":s.scale.map(number),"fontStack":s.font_stack,"textColor":s.text_color.as_ref().map(color),
                "verticalAlign":s.vertical_align
            })).collect::<Vec<_>>();
            json!({"t":"formatted","sections":sections})
        }
        _ => json!({"t":"unsupported"}),
    }
}

// Only context values use the single-key escape. Expression literals are always Style Spec JSON.
pub(super) fn decode(v: &J) -> Value {
    match v {
        J::Object(m) => {
            if m.len() == 1
                && let Some(tag) = v["__special"].as_str()
            {
                match tag {
                    "nan" => return Value::Number(f64::NAN),
                    "inf" => return Value::Number(f64::INFINITY),
                    "-inf" => return Value::Number(f64::NEG_INFINITY),
                    "-0" => return Value::Number(-0.),
                    _ => {}
                }
            }
            let mut obj = Object::new();
            for (k, val) in m {
                obj.insert(k.as_str().into(), decode(val));
            }
            Value::Object(Arc::new(obj))
        }
        J::Array(a) => Value::Array(a.iter().map(decode).collect()),
        _ => Value::from_json(v),
    }
}

fn object(v: &J) -> Result<Arc<Object>, &'static str> {
    if v.is_null() {
        return Ok(Arc::new(Object::new()));
    }
    match decode(v) {
        Value::Object(o) => Ok(o),
        _ => Err("Expected a properties or state object"),
    }
}

fn parse_error(errors: &ml_style_vm::ParseErrors) -> J {
    let errors = errors.iter().map(|e| json!({"key":e.path,"message":e.message})).collect::<Vec<_>>();
    json!({"status":"parse_error","errors":errors})
}

/// Compiled input for one request. Each case is evaluated the same way.
enum Program {
    Expression(Expression),
    Filter(Expression),
    Property(ml_style_vm::PropertyValue),
}

impl Program {
    fn evaluate(&self, ctx: &EvalContext) -> J {
        let result = match self {
            Self::Expression(e) => e.try_evaluate(ctx),
            // featureFilter evaluates with error handling. A runtime error yields the default `false`.
            Self::Filter(e) => Ok(e.evaluate(ctx)),
            Self::Property(p) => p.try_evaluate(ctx),
        };
        match result {
            Ok(v) => json!({"ok":encode(&v)}),
            Err(e) => json!({"runtime_error":e.message,"path":e.path}),
        }
    }
}

/// Split `paint.<name>` or `layout.<name>`.
pub(super) fn property_path(req: &J) -> Result<(&str, &str, &str), &'static str> {
    let layer_type = req["layerType"].as_str().ok_or("Expected a layerType string")?;
    let (section, name) = req["property"]
        .as_str()
        .and_then(|p| p.split_once('.'))
        .filter(|(s, _)| matches!(*s, "paint" | "layout"))
        .ok_or("Expected a property named paint.<name> or layout.<name>")?;
    Ok((layer_type, section, name))
}

fn reference_spec(layer_type: &str, section: &str, name: &str) -> Result<J, &'static str> {
    static REFERENCE: std::sync::LazyLock<J> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../reference/v8.json")).expect("bundled reference")
    });
    let group = format!("{section}_{layer_type}");
    REFERENCE.get(&group).and_then(|g| g.get(name)).cloned().ok_or("Unknown property for this layer type")
}

/// Load the value in a one-layer style. Validation errors at the property path count as
/// load-time rejection, like GL JS validating a style before use. Any other error is a
/// protocol error. Otherwise read the compiled value. `StyleCompiler::compile` returns the
/// same fallback style as `Style::parse_lenient` together with the validation diagnostics.
fn load_property(req: &J, input: &J) -> Result<Result<ml_style_vm::PropertyValue, J>, String> {
    let (layer_type, section, name) = property_path(req)?;
    reference_spec(layer_type, section, name)?;
    // `line-gradient` requires a GeoJSON source with line metrics.
    let source = if layer_type == "raster" {
        json!({"type":"raster"})
    } else {
        json!({"type":"geojson","data":{"type":"FeatureCollection","features":[]},"lineMetrics":true})
    };
    let style = json!({"version":8,"sources":{"s":source},"layers":[{
        "id":"l","type":layer_type,"source":"s",section:{name:input}
    }]});
    let compilation = StyleCompiler::new().compile(&style);
    // Paths quote names that are not identifiers, as in `layers[0].paint["circle-radius"]`.
    let prefixes = [format!("layers[0].{section}.{name}"), format!("layers[0].{section}[{name:?}]")];
    let mut errors = Vec::new();
    for d in compilation.diagnostics().iter().filter(|d| d.severity == Severity::Error) {
        let at_property = prefixes.iter().any(|prefix| {
            d.path
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| !rest.starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_'))
        });
        if !at_property {
            return Err(format!("Unexpected validation error outside the property: {}: {}", d.path, d.message));
        }
        errors.push(json!({"key":d.path,"message":d.message}));
    }
    if !errors.is_empty() {
        return Ok(Err(json!({"status":"parse_error","errors":errors})));
    }
    let layer = compilation.style().layers().first().ok_or("The layer was not compiled")?;
    let value =
        if section == "paint" { layer.paint_properties().get(name) } else { layer.layout_properties().get(name) };
    Ok(Ok(value.ok_or("The property was not compiled")?.clone()))
}

pub(super) fn with_case(c: &J, eval: impl FnOnce(&EvalContext<'_>) -> J) -> Result<J, &'static str> {
    if !c.is_object() {
        return Err("Expected a case object");
    }
    let z = match c.get("zoom").map(decode) {
        None => 0.,
        Some(Value::Number(n)) => n,
        _ => return Err("Expected a numeric zoom"),
    };
    let f = &c["feature"];
    if !f.is_null() && !f.is_object() {
        return Err("Expected a feature object");
    }
    let ty = match f.get("type") {
        None => GeometryType::Point,
        Some(t) => t
            .as_u64()
            .filter(|n| (1..=3).contains(n))
            .and_then(|n| u32::try_from(n).ok())
            .and_then(GeometryType::from_mvt)
            .ok_or("Expected MVT geometry type 1, 2 or 3")?,
    };
    let mut feature = Feature::new(Properties::Object(object(&f["properties"])?)).with_geometry_type(ty);
    feature.id = f.get("id").map(decode);
    let fs = object(&c["featureState"])?;
    let images: Vec<String> = c
        .get("availableImages")
        .map(|a| serde_json::from_value(a.clone()))
        .transpose()
        .map_err(|_| "Expected image names")?
        .unwrap_or_default();
    let ctx = EvalContext::at_zoom(z).with_feature_with_state(&feature, &fs).with_available_images(&images);
    Ok(eval(&ctx))
}

pub fn evaluate(req: &J) -> Result<J, String> {
    if req.get("style").is_some() {
        return super::style::evaluate(req).map_err(String::from);
    }
    let input = req.get("expression").ok_or("Missing expression")?;
    let cases = req["cases"].as_array().filter(|a| !a.is_empty()).ok_or("Expected a non-empty cases array")?;
    let spec = &req["spec"];
    if !spec.is_null() && !spec.is_object() {
        return Err("Expected a property specification".into());
    }
    let state = req.get("globalState").filter(|s| !s.is_null()).map(object).transpose()?.map(GlobalState::from);
    let program = match req.get("mode").map_or(Some("expression"), J::as_str) {
        Some("expression") => compile_expression(input, spec, state.as_ref()).map(Program::Expression),
        Some("filter") => compile_filter(input, state.as_ref()).map(Program::Filter),
        Some("function") => match load_property(req, input)? {
            Ok(value) => Ok(Program::Property(value)),
            Err(rejected) => return Ok(rejected),
        },
        Some("function-convert") => {
            // Convert only values that pass validation. convertFunction assumes valid input.
            if let Err(rejected) = load_property(req, input)? {
                return Ok(rejected);
            }
            let (layer_type, section, name) = property_path(req)?;
            let spec = reference_spec(layer_type, section, name)?;
            compile_property_expression(input, &spec, state.as_ref()).map(Program::Expression)
        }
        _ => return Err("Unknown mode".into()),
    };
    let program = match program {
        Ok(p) => p,
        Err(errors) => return Ok(parse_error(&errors)),
    };
    let mut results = Vec::new();
    for c in cases {
        results.push(with_case(c, |ctx| program.evaluate(ctx))?);
    }
    Ok(json!({"status":"ok","results":results}))
}
