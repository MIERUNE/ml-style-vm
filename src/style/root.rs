//! Properties evaluated once per camera position, without a feature.
use super::{DiagnosticCode, Light, Projection, PropertyName, Sky, Terrain};
use crate::Object;
use crate::{Dependencies, Node, PropertyValue, Spec, Value};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::marker::PhantomData;
use serde_json::Value as J;

pub(crate) struct Field {
    pub(crate) name: &'static str,
    pub(crate) spec: &'static Spec<'static>,
    pub(crate) required: bool,
    pub(crate) transition: bool,
    pub(crate) min: Option<f64>,
    pub(crate) max: Option<f64>,
}

// Only generated section keys can provide the reference metadata.
pub(crate) trait Section {
    const NAME: &'static str;
    const FIELDS: &'static [Field];
    fn slot(self) -> usize;
}

/// A key from one root section of the bundled style reference.
///
/// ```compile_fail
/// fn fields<K: ml_style_vm::style::RootKey>() { let _ = K::FIELDS; }
/// ```
#[expect(private_bounds, reason = "Only generated keys may access section metadata")]
pub trait RootKey: Section + Copy + Eq + core::fmt::Debug + for<'a> PropertyName<'a, Self> {
    /// JSON spelling of the property.
    fn name(self) -> &'static str {
        Self::FIELDS[self.slot()].name
    }

    /// Look up a key by its JSON spelling.
    fn from_name(name: &str) -> Option<Self>;
}

/// Properties of a declared light, sky, terrain or projection section.
///
/// Keys from other sections are rejected at compile time.
///
/// ```compile_fail
/// use ml_style_vm::style::{Light, RootProperties, Sky};
/// fn example(light: &RootProperties<Light>) {
///     light.evaluate(Sky::SkyColor, &ml_style_vm::Environment::at_zoom(14.));
/// }
/// ```
#[derive(Debug, Clone)]
pub struct RootProperties<K: RootKey> {
    values: Box<[Option<PropertyValue>]>,
    key: PhantomData<K>,
}

type Report<'a> = &'a mut dyn FnMut(DiagnosticCode, String, String);

pub(super) struct Sections {
    pub light: Option<RootProperties<Light>>,
    pub sky: Option<RootProperties<Sky>>,
    pub terrain: Option<RootProperties<Terrain>>,
    pub projection: Option<RootProperties<Projection>>,
}

pub(super) fn sections(style: &J, state: &Arc<Object>, report: Report<'_>) -> Sections {
    Sections {
        light: RootProperties::compile(style, state, report),
        sky: RootProperties::compile(style, state, report),
        terrain: RootProperties::compile(style, state, report),
        projection: RootProperties::compile(style, state, report),
    }
}

impl<K: RootKey> RootProperties<K> {
    /// Return the section bound to new style defaults, or `None` if all of its
    /// inputs still match. Runtime overrides remain in the evaluation environment.
    /// Use the defaults from [`super::LayerEditor::state_defaults`] after a batch.
    pub fn rebind_state_defaults(&self, defaults: &crate::GlobalState) -> Option<Self> {
        let mut next = None;
        for (i, value) in self.values.iter().enumerate() {
            let Some(expr) = value.as_ref().and_then(PropertyValue::as_expression) else { continue };
            let Some(old) = expr.dynamic_defaults.as_ref() else { continue };
            if Arc::ptr_eq(old, &defaults.0)
                || expr.all_global_state_keys(|key| {
                    let previous = old.get(key).unwrap_or(&Value::Null);
                    previous.cache_eq(defaults.values().get(key).unwrap_or(&Value::Null))
                })
            {
                continue;
            }
            let mut bound = expr.clone();
            bound.dynamic_defaults = Some(defaults.0.clone());
            next.get_or_insert_with(|| self.clone()).values[i] = Some(PropertyValue::from(bound));
        }
        next
    }

    /// Compile this section (for example `projection`) from a borrowed style, as
    /// [`Style::parse_lenient`](super::Style::parse_lenient) does: invalid properties take their
    /// defaults, and expressions read the style's declared global state. None if the section is
    /// absent or not an object.
    ///
    /// ```
    /// use ml_style_vm::{Environment, Value, style::{Projection, RootProperties}};
    /// let style = serde_json::json!({"projection": {"type": "globe"}, "layers": []});
    /// let projection = RootProperties::<Projection>::from_style(&style).unwrap();
    /// let value = projection.evaluate(Projection::Type, &Environment::at_zoom(3.0));
    /// assert_eq!(value.as_ref().and_then(Value::as_str), Some("globe"));
    /// ```
    pub fn from_style(style: &J) -> Option<Self> {
        let state = Arc::new(crate::GlobalState::defaults(&style["state"]));
        Self::compile(style, &state, &mut |_, _, _| {})
    }

    /// Look up a property by key or JSON name, including static defaults.
    /// Omitted ambient light properties have no stored value. Use [Self::evaluate]
    /// to resolve their defaults at the requested zoom.
    pub fn get<'a>(&self, name: impl PropertyName<'a, K>) -> Option<&PropertyValue> {
        let key = match name.resolve() {
            Ok(key) => key,
            Err(name) => K::from_name(name)?,
        };
        self.values[key.slot()].as_ref()
    }

    /// Evaluate with the environment's zoom and global state. Ambient light
    /// fallbacks use the same environment as the requested property.
    /// Unknown keys and missing required properties return None.
    pub fn evaluate<'a>(&self, name: impl PropertyName<'a, K>, env: &crate::Environment<'_>) -> Option<Value> {
        let key = match name.resolve() {
            Ok(key) => key,
            Err(name) => K::from_name(name)?,
        };
        let ctx = crate::EvalContext::from(env);
        let value = self.get(key).map(|property| property.evaluate(&ctx));
        match (K::NAME, key.name()) {
            ("light", "ambient-color") if value.as_ref().is_none_or(Value::is_null) => {
                Some(self.get("color")?.evaluate(&ctx))
            }
            ("light", "ambient-intensity") if !value.as_ref().and_then(Value::as_f64).is_some_and(f64::is_finite) => {
                Some(Value::Number(1. - self.get("intensity")?.evaluate(&ctx).as_f64()?))
            }
            _ => value,
        }
    }
}

impl RootProperties<Projection> {
    /// MapLibre GL JS globeness (`0.0` = flat Web Mercator, `1.0` = vertical-perspective
    /// globe, `0.0..=1.0` = transition between them) for `projection.type` at `env`.
    ///
    /// Expands the `"globe"` shorthand using MapLibre GL JS's zoom `11..12` transition.
    pub fn globeness(&self, env: &crate::Environment<'_>) -> f64 {
        let Some(val) = self.evaluate(Projection::Type, env) else {
            return 0.0;
        };
        let zoom = env.globals.zoom;
        let name_globeness = |name: &str| match name {
            "vertical-perspective" => 1.0,
            "globe" => {
                if zoom.is_nan() {
                    0.0
                } else {
                    (12.0 - zoom).clamp(0.0, 1.0)
                }
            }
            _ => 0.0,
        };
        match &val {
            Value::String(name) => name_globeness(name),
            Value::ProjectionDefinition(def) => {
                let from = name_globeness(&def.from);
                let to = name_globeness(&def.to);
                let blended = from + (to - from) * def.transition;
                if blended.is_nan() { 0.0 } else { blended.clamp(0.0, 1.0) }
            }
            _ => 0.0,
        }
    }
}

impl<K: RootKey> RootProperties<K> {
    fn compile(style: &J, state: &Arc<Object>, report: Report<'_>) -> Option<Self> {
        let (name, fields) = (K::NAME, K::FIELDS);
        let value = style.get(name)?;
        let Some(input) = value.as_object() else {
            report(DiagnosticCode::Structure, name.into(), "Expected an object.".into());
            return None;
        };
        for (key, v) in input {
            if fields.iter().any(|f| f.name == key) {
                continue;
            }
            let path = format!("{name}.{key}");
            if key.strip_suffix("-transition").is_some_and(|k| fields.iter().any(|f| f.name == k && f.transition)) {
                check_transition(v, &path, report);
            } else {
                report(DiagnosticCode::Structure, path, "Unknown property.".into());
            }
        }
        let mut values = Vec::with_capacity(fields.len());
        for field in fields {
            let property = match input.get(field.name) {
                Some(v) => field.compile(v, state, &format!("{name}.{}", field.name), report),
                None => {
                    // GL JS accepts empty terrain settings. Lint checks the source reference.
                    if field.required && (name, field.name) != ("terrain", "source") {
                        report(
                            DiagnosticCode::Structure,
                            format!("{name}.{}", field.name),
                            "Required property missing.".into(),
                        );
                    }
                    None
                }
            };
            values.push(
                property.or_else(|| {
                    field.spec.default_json().map(|_| PropertyValue::from(crate::spec_default(field.spec)))
                }),
            );
        }
        Some(Self { values: values.into_boxed_slice(), key: PhantomData })
    }
}

impl Field {
    fn compile(&self, input: &J, state: &Arc<Object>, path: &str, report: Report<'_>) -> Option<PropertyValue> {
        use DiagnosticCode::*;
        let spec = self.spec;
        if !crate::is_expression(input)
            && let Err(error) = crate::parse::check_literal(input)
        {
            report(PropertyRange, format!("{path}{}", error.path), error.message);
            return None;
        }
        if spec.zoom && input.get("stops").is_some() {
            return self.zoom_function(input, path, report);
        }
        let value = if crate::is_expression(input) {
            if !spec.zoom {
                report(PropertyType, path.into(), "Expected a literal value.".into());
                return None;
            }
            let expr = match crate::compile_with_spec(input, spec, None, true)
                .map(|e| super::programs::ExpressionState::Shared(state).apply(e))
            {
                Ok(e) => e,
                Err(errors) => {
                    for e in errors {
                        report(Compilation, format!("{path}{}", e.path), e.message);
                    }
                    return None;
                }
            };
            if !(Dependencies::ZOOM | Dependencies::GLOBAL_STATE).contains(expr.dependencies()) {
                report(Compilation, path.into(), "Only zoom may vary in this expression.".into());
                return None;
            }
            match &expr.expr.node {
                Node::Literal(v) => v.clone(),
                _ => return Some(PropertyValue::from(expr)),
            }
        } else {
            // A projection transition can itself be an object. Layer property
            // compilation would interpret that object as a legacy function.
            let Some(p) = crate::decode_property_value(input, spec.ty) else {
                report(PropertyType, path.into(), format!("Invalid {}.", spec.ty));
                return None;
            };
            p
        };
        self.checked_value(value, path, report)
    }

    fn zoom_function(&self, input: &J, path: &str, report: Report<'_>) -> Option<PropertyValue> {
        let invalid = |report: Report<'_>| {
            report(
                DiagnosticCode::PropertyType,
                path.into(),
                "Expected a zoom function with ordered numeric stops.".into(),
            );
            None
        };
        let Some(stops) = input["stops"].as_array().filter(|s| !s.is_empty()) else { return invalid(report) };
        if input.get("property").is_some()
            || input.get("base").is_some_and(|n| n.as_f64().is_none_or(|b| b <= 0.))
            || input.get("type").is_some_and(|t| t != "interval" && (t != "exponential" || !self.spec.interpolated))
        {
            return invalid(report);
        }
        let mut previous = None;
        for (i, stop) in stops.iter().enumerate() {
            let Some(zoom) = stop[0].as_f64() else { return invalid(report) };
            if super::validation::descending_stop(previous, zoom) {
                report(
                    DiagnosticCode::PropertyRange,
                    format!("{path}.stops[{i}][0]"),
                    "Zoom stops must be in ascending order.".into(),
                );
                return None;
            }
            if stop.as_array().is_none_or(|pair| pair.len() != 2) {
                return invalid(report);
            }
            previous = Some(zoom);
            let at = format!("{path}.stops[{i}][1]");
            let Some(value) = crate::decode_property_value(&stop[1], self.spec.ty) else {
                report(DiagnosticCode::PropertyType, at, format!("Invalid {}.", self.spec.ty));
                return None;
            };
            self.checked_value(value, &at, report)?;
        }
        crate::LegacyFunction::compile(input, self.spec)
            .map(|f| PropertyValue::from_legacy(f.into()))
            .or_else(|| invalid(report))
    }

    fn checked_value(&self, value: Value, path: &str, report: Report<'_>) -> Option<PropertyValue> {
        use DiagnosticCode::{PropertyRange, PropertyType};
        let spec = self.spec;
        let valid = match (spec.ty, &value) {
            ("number", Value::Number(n)) => {
                if !n.is_finite() || self.min.is_some_and(|min| *n < min) || self.max.is_some_and(|max| *n > max) {
                    report(PropertyRange, path.into(), format!("{n} is outside the allowed range."));
                    return None;
                }
                true
            }
            ("color", Value::Color(_)) | ("string", Value::String(_)) => true,
            ("enum", Value::String(s)) => spec.enum_values().contains(s),
            ("array", Value::Array(a)) => {
                spec.length.is_none_or(|n| n == a.len()) && a.iter().all(|x| x.as_f64().is_some())
            }
            ("projectionDefinition", v) => crate::expr::valid_projection(v),
            _ => false,
        };
        if !valid {
            report(PropertyType, path.into(), format!("Expected a valid {}.", spec.ty));
            return None;
        }
        Some(PropertyValue::from(value))
    }
}

pub(super) fn check_transition(value: &J, path: impl core::fmt::Display, report: Report<'_>) {
    let Some(fields) = value.as_object() else {
        report(DiagnosticCode::Structure, path.to_string(), "Expected a transition object.".into());
        return;
    };
    for (key, v) in fields {
        if !matches!(key.as_str(), "duration" | "delay") {
            report(DiagnosticCode::Structure, format!("{path}.{key}"), "Unknown transition property.".into());
        } else if !v.as_f64().is_some_and(|n| n >= 0.) {
            report(DiagnosticCode::PropertyRange, format!("{path}.{key}"), "Expected nonnegative milliseconds.".into());
        }
    }
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Corrupt, Reader, Result, Wire, Writer};
    impl<K: RootKey> Wire for RootProperties<K> {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.values)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let values = r.get::<Box<[Option<PropertyValue>]>>()?;
            if values.len() != K::FIELDS.len() {
                return Err(Corrupt);
            }
            Ok(Self { values, key: PhantomData })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Environment, GlobalState};
    use serde_json::json;

    #[test]
    fn projection_globeness_matches_gl_js_curve_and_state_overrides() {
        let globe = RootProperties::<Projection>::from_style(&json!({"projection": {"type": "globe"}})).unwrap();
        assert_eq!(globe.globeness(&Environment::at_zoom(3.0)), 1.0);
        assert_eq!(globe.globeness(&Environment::at_zoom(11.0)), 1.0);
        assert_eq!(globe.globeness(&Environment::at_zoom(11.5)), 0.5);
        assert_eq!(globe.globeness(&Environment::at_zoom(12.0)), 0.0);
        assert_eq!(globe.globeness(&Environment::at_zoom(f64::NAN)), 0.0);

        let dynamic = RootProperties::<Projection>::from_style(&json!({
            "state": {"p": {"default": "mercator"}},
            "projection": {"type": ["global-state", "p"]}
        }))
        .unwrap();
        assert_eq!(dynamic.globeness(&Environment::at_zoom(2.0)), 0.0);
        let override_state = GlobalState::from_values(&json!({"p": "vertical-perspective"})).unwrap();
        assert_eq!(dynamic.globeness(&Environment::at_zoom(15.0).with_global_state(override_state)), 1.0);

        let transition = RootProperties::<Projection>::from_style(&json!({
            "projection": {"type": ["interpolate", ["linear"], ["zoom"], 4, "vertical-perspective", 6, "mercator"]}
        }))
        .unwrap();
        assert_eq!(transition.globeness(&Environment::at_zoom(4.0)), 1.0);
        assert_eq!(transition.globeness(&Environment::at_zoom(5.0)), 0.5);
        assert_eq!(transition.globeness(&Environment::at_zoom(6.0)), 0.0);
    }
}
