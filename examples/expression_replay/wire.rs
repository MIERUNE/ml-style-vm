//! JSONL adapter for raw expression evaluation. Keep tags in sync with oracle.mjs.
use ml_style_vm::{
    EvalContext, Feature, GeometryType, GlobalState, Object, Properties, Value, color::Color, compile_expression,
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

pub fn evaluate(req: &J) -> Result<J, &'static str> {
    let input = req.get("expression").ok_or("Missing expression")?;
    let cases = req["cases"].as_array().filter(|a| !a.is_empty()).ok_or("Expected a non-empty cases array")?;
    let spec = &req["spec"];
    if !spec.is_null() && !spec.is_object() {
        return Err("Expected a property specification");
    }
    let state = req.get("globalState").filter(|s| !s.is_null()).map(object).transpose()?.map(GlobalState::from);
    let parsed = compile_expression(input, spec, state.as_ref());
    let expr = match parsed {
        Ok(e) => e,
        Err(errors) => {
            let errors = errors.iter().map(|e| json!({"key":e.path,"message":e.message})).collect::<Vec<_>>();
            return Ok(json!({"status":"parse_error","errors":errors}));
        }
    };
    let mut results = Vec::new();
    for c in cases {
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
        let ctx = EvalContext::at_zoom(z).with_feature(&feature).with_feature_state(&fs).with_available_images(&images);
        let result = match expr.try_evaluate(&ctx) {
            Ok(v) => json!({"ok":encode(&v)}),
            Err(e) => json!({"runtime_error":e.message,"path":e.path}),
        };
        results.push(result);
    }
    Ok(json!({"status":"ok","results":results}))
}
