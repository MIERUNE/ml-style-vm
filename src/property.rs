//! Evaluation of compiled style properties with camera and feature inputs.

use crate::function::LegacyFunction;
use crate::{Dependencies, EvalContext, Expression, Interpolation, Kind, Value};
use alloc::{borrow::Cow, sync::Arc};

/// Zoom metadata for a compiled property. The stops describe the zoom axis,
/// independently of any feature lookup performed at each stop.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ZoomCurve<'a> {
    /// Classification by feature and zoom dependence.
    pub kind: Kind,
    /// Zoom thresholds, borrowed from expressions or extracted from legacy functions.
    pub stops: Cow<'a, [f64]>,
    /// GL JS interpolation metadata for blending values sampled at zoom stops.
    /// Legacy composite functions report linear blending even when direct
    /// evaluation between the stops uses an exponential base.
    pub interpolation: Option<Interpolation>,
}

/// A compiled property. Use [`Self::evaluate`] for the effective value and
/// [`Self::as_expression`] to inspect an expression without cloning it.
///
/// Constants and expressions can be supplied via [`From`].
#[derive(Debug, Clone)]
pub struct PropertyValue(pub(crate) PropertyRepr);

#[derive(Debug, Clone)]
pub(crate) enum PropertyRepr {
    Constant(Value),
    Expr(Arc<Expression>),
    /// A function declared using the older stop-table syntax.
    Function(Arc<LegacyFunction>),
}

impl From<Value> for PropertyValue {
    fn from(value: Value) -> Self {
        Self(PropertyRepr::Constant(value))
    }
}

impl From<Expression> for PropertyValue {
    fn from(expr: Expression) -> Self {
        Self::from(Arc::new(expr))
    }
}

impl From<Arc<Expression>> for PropertyValue {
    fn from(expr: Arc<Expression>) -> Self {
        Self(PropertyRepr::Expr(expr))
    }
}

impl PropertyValue {
    pub(crate) fn from_legacy(function: Arc<LegacyFunction>) -> Self {
        // Empty camera tables always evaluate to their fallback. Exposing one
        // as a curve would leave size interpolation without a single endpoint.
        if let Some(value) = function.empty_camera_default() {
            return Self::from(value.clone());
        }
        Self(PropertyRepr::Function(function))
    }

    /// Borrow a stored value, including a literal default. An expression can
    /// be [`constant`](Self::is_constant) without storing a literal.
    pub fn as_literal(&self) -> Option<&Value> {
        match &self.0 {
            PropertyRepr::Constant(value) => Some(value),
            _ => None,
        }
    }

    /// Borrow the compiled expression, if present.
    pub fn as_expression(&self) -> Option<&Expression> {
        match &self.0 {
            PropertyRepr::Expr(expr) => Some(expr),
            _ => None,
        }
    }

    /// Borrow a function written in legacy stop-table syntax, if present.
    #[cfg(test)]
    pub(crate) fn as_legacy_function(&self) -> Option<&LegacyFunction> {
        match &self.0 {
            PropertyRepr::Function(function) => Some(function),
            _ => None,
        }
    }

    /// Evaluation inputs for constants, compiled expressions and legacy functions.
    pub fn dependencies(&self) -> Dependencies {
        match &self.0 {
            PropertyRepr::Constant(_) => Dependencies::default(),
            PropertyRepr::Expr(e) => e.dependencies(),
            PropertyRepr::Function(f) if f.is_composite() => Dependencies::ZOOM | Dependencies::FEATURE_PROPERTIES,
            PropertyRepr::Function(f) if f.is_zoom_dependent() => Dependencies::ZOOM,
            PropertyRepr::Function(_) => Dependencies::FEATURE_PROPERTIES,
        }
    }

    /// Whether this is a constant or an expression classified as [`Kind::Constant`].
    /// Use [`Self::is_input_independent`] to check for additional runtime inputs.
    pub fn is_constant(&self) -> bool {
        matches!(&self.0, PropertyRepr::Constant(_)) || self.as_expression().is_some_and(|e| e.kind == Kind::Constant)
    }

    /// True if no external evaluation inputs are required, including image availability.
    /// This does not guarantee successful evaluation or stable object identity.
    pub fn is_input_independent(&self) -> bool {
        self.dependencies().is_empty()
    }

    /// Return the value when no external evaluation inputs are required
    /// ([`Self::is_input_independent`]).
    ///
    /// Literal properties clone their stored value; input-independent expressions
    /// evaluate once against a default [`EvalContext`].
    pub fn input_independent_value(&self) -> Option<Value> {
        match &self.0 {
            PropertyRepr::Constant(value) => Some(value.clone()),
            PropertyRepr::Expr(expr) if expr.is_input_independent() => Some(expr.evaluate(&EvalContext::default())),
            _ => None,
        }
    }

    /// Whether the property can be evaluated without the current zoom.
    pub fn is_zoom_constant(&self) -> bool {
        !self.dependencies().contains(Dependencies::ZOOM)
    }

    /// Whether the compiled property is a top-level `step` expression.
    pub fn is_step(&self) -> bool {
        self.as_expression().is_some_and(Expression::is_step)
    }

    /// Borrow a fast color-ramp sampler when the property is a top-level color `interpolate`
    /// expression with constant stops. See [`Expression::color_ramp`].
    pub fn color_ramp(&self) -> Option<crate::expr::ColorRamp<'_>> {
        self.as_expression().and_then(Expression::color_ramp)
    }

    /// Borrow the input stop thresholds of a top-level `interpolate` expression.
    /// See [`Expression::interpolate_labels`].
    pub fn interpolate_labels(&self) -> Option<&[f64]> {
        self.as_expression().and_then(Expression::interpolate_labels)
    }

    /// Evaluate with all runtime inputs, including feature state and image availability.
    /// Expressions apply the same defaults as [`Expression::evaluate`].
    pub fn evaluate(&self, ctx: &EvalContext) -> Value {
        match &self.0 {
            PropertyRepr::Constant(value) => value.clone(),
            PropertyRepr::Expr(expression) => expression.evaluate(ctx),
            PropertyRepr::Function(function) => function.evaluate(ctx),
        }
    }

    /// Return the effective color by value. See [`Expression::evaluate_color`].
    pub fn evaluate_color(&self, ctx: &EvalContext) -> Option<crate::color::Color> {
        match &self.0 {
            PropertyRepr::Constant(value) => value.copied_color(),
            PropertyRepr::Expr(expr) => expr.evaluate_color(ctx),
            PropertyRepr::Function(function) => function.evaluate(ctx).copied_color(),
        }
    }

    /// Return the raw expression result or its runtime error before default substitution.
    /// Constants and legacy functions return their normal values, including any
    /// fallback selected by the legacy function itself.
    pub fn try_evaluate(&self, ctx: &EvalContext) -> Result<Value, crate::RuntimeError> {
        match &self.0 {
            PropertyRepr::Expr(expression) => expression.try_evaluate(ctx),
            PropertyRepr::Constant(value) => Ok(value.clone()),
            PropertyRepr::Function(function) => Ok(function.evaluate(ctx)),
        }
    }

    /// Describe the zoom dependency and thresholds of the outer camera curve.
    /// Expressions borrow the compiled stops. Legacy functions extract them from the stop table.
    ///
    /// For legacy composite functions, the curve describes linear blending of
    /// stop samples for GL JS symbol sizing. [`Self::evaluate`] uses the declared
    /// base directly. With base 2 and stops at zooms 0 and 2, the upper stop
    /// has weight 1/2 at zoom 1 for rendering and 1/3 for direct evaluation.
    pub fn curve(&self) -> ZoomCurve<'_> {
        let (kind, stops, interpolation): (_, Cow<'_, [f64]>, _) = match &self.0 {
            PropertyRepr::Constant(_) => (Kind::Constant, Cow::Borrowed(&[]), None),
            PropertyRepr::Expr(e) => (e.kind(), Cow::Borrowed(e.zoom_stops()), e.interpolation()),
            PropertyRepr::Function(f) => {
                let kind = match (f.is_zoom_dependent(), f.is_composite()) {
                    (_, true) => Kind::Composite,
                    (true, false) => Kind::Camera,
                    (false, _) => Kind::Source,
                };
                let (stops, interp) = f.zoom_curve();
                (kind, Cow::Owned(stops), interp)
            }
        };
        ZoomCurve { kind, stops, interpolation }
    }

    /// Whether the property can be evaluated independently of the feature.
    pub fn is_feature_constant(&self) -> bool {
        match &self.0 {
            PropertyRepr::Constant(_) => true,
            PropertyRepr::Expr(e) => e.is_feature_constant(),
            PropertyRepr::Function(f) => f.is_zoom_dependent() && !f.is_composite(),
        }
    }

    /// Check whether evaluating requires the feature's coordinates.
    pub fn needs_geometry(&self) -> bool {
        self.as_expression().is_some_and(Expression::needs_geometry)
    }
}

#[cfg(feature = "archive")]
wrapper!(PropertyValue);

#[cfg(feature = "archive")]
variants!(PropertyRepr {
    0 => Constant(a),
    1 => Expr(a),
    2 => Function(a),
});

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn property_value_helpers_forward_constant_step_and_ramp_metadata() {
        let lit = PropertyValue::from(Value::Number(4.0));
        assert_eq!(lit.input_independent_value().and_then(|v| v.as_f64()), Some(4.0));
        assert!(!lit.is_step());
        assert!(lit.color_ramp().is_none());
        assert!(lit.interpolate_labels().is_none());

        let const_expr = PropertyValue::from(
            crate::compile_expression(&json!(["+", 1, 2]), &json!({"type": "number"}), None).unwrap(),
        );
        assert_eq!(const_expr.input_independent_value().and_then(|v| v.as_f64()), Some(3.0));

        let zoom_expr = PropertyValue::from(
            crate::compile_expression(
                &json!(["step", ["zoom"], 1, 10, 4]),
                &json!({"type": "number", "expression": {"interpolated": false, "parameters": ["zoom"]}}),
                None,
            )
            .unwrap(),
        );
        assert!(zoom_expr.input_independent_value().is_none());
        assert!(zoom_expr.is_step());

        let ramp_expr = PropertyValue::from(
            crate::compile_expression(
                &json!(["interpolate", ["linear"], ["line-progress"], 0, "red", 1, "blue"]),
                &json!({"type": "color", "expression": {"interpolated": true, "parameters": ["line-progress"]}}),
                None,
            )
            .unwrap(),
        );
        assert!(ramp_expr.color_ramp().is_some());
        assert_eq!(ramp_expr.interpolate_labels(), Some(&[0.0, 1.0][..]));
    }
}
