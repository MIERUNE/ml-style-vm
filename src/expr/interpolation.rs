//! Stop selection, interpolation curves and blending between stop outputs.

use super::{EvalResult, Expr, Node, RuntimeError, TreeContext, runtime_error};
use crate::math;
use crate::{
    color::{Color, ColorSpace},
    types::Type,
    value::{ProjectionDefinition, Value},
};
use alloc::boxed::Box;
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Curve mapping an input between two stops to a blending weight.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub enum Interpolation {
    /// Uniform change across the interval.
    Linear,
    /// Exponential change with the supplied base, linear for base one.
    Exponential(f64),
    /// Cubic Bézier control points in `[x1, y1, x2, y2]` order.
    CubicBezier([f64; 4]),
}

impl Interpolation {
    /// The denominator depends only on the compiled stop interval.
    pub(crate) fn exponential_denominators(self, labels: &[f64]) -> Option<Box<[f64]>> {
        let Self::Exponential(base) = self else { return None };
        if base == 1.0 || labels.len() < 2 {
            return None;
        }
        Some(labels.windows(2).map(|pair| math::powf(base, pair[1] - pair[0]) - 1.0).collect())
    }

    /// Compute the upper stop weight for an input between the given bounds.
    pub fn factor(&self, input: f64, lower: f64, upper: f64) -> f64 {
        match *self {
            Interpolation::Linear => exponential_interpolation(input, 1.0, lower, upper),
            Interpolation::Exponential(base) => exponential_interpolation(input, base, lower, upper),
            Interpolation::CubicBezier(c) => {
                unit_bezier(c[0], c[1], c[2], c[3], exponential_interpolation(input, 1.0, lower, upper))
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct InterpolateNode {
    // Coordinates in the requested space for literal color stops. Keep the
    // original colors for exact endpoints, including the RGB of transparent stops.
    pub colors: ColorStops,
    pub space: ColorSpace,
    pub interpolation: Interpolation,
    pub(crate) exponential_denominators: Option<Box<[f64]>>,
    pub input: Expr,
    pub labels: Vec<f64>,
    pub outputs: Vec<Expr>,
    pub key: String,
}

#[derive(Debug, Clone)]
pub enum ColorStops {
    Other,
    Rgb,
    Converted(Box<[[f64; 4]]>),
}

impl ColorStops {
    pub fn prepare(space: ColorSpace, outputs: &[Expr]) -> Self {
        if !outputs.iter().all(|e| matches!(e.node, Node::Literal(Value::Color(_)))) {
            return Self::Other;
        }
        if space == ColorSpace::Rgb || outputs.len() == 1 {
            return Self::Rgb;
        }
        Self::Converted(outputs.iter().map(|e| literal_color(e).components(space)).collect())
    }
}

// Called only for stops checked by ColorStops::prepare.
fn literal_color(e: &Expr) -> Color {
    let Node::Literal(Value::Color(c)) = &e.node else { unreachable!() };
    **c
}

/// A top-level color interpolation with fixed outputs, borrowed from a compiled expression.
/// Positions are the numeric input to the interpolation, after any input expression.
#[derive(Clone, Copy)]
pub struct ColorRamp<'a>(&'a InterpolateNode);

impl ColorRamp<'_> {
    pub(crate) fn evaluate(self, ctx: &super::EvalContext) -> Result<Color, RuntimeError> {
        if self.0.labels.len() == 1 {
            // A single stop does not evaluate its input.
            return Ok(literal_color(&self.0.outputs[0]));
        }
        let input = self.0.input.eval_number(&TreeContext::new(ctx))?;
        self.sample(input, &mut 0)
    }

    /// Sample arbitrary positions in order. Adjacent samples reuse the current
    /// stop interval when possible. A NaN error affects only that position.
    pub fn samples(
        self,
        positions: impl IntoIterator<Item = f64>,
    ) -> impl Iterator<Item = Result<Color, RuntimeError>> {
        let mut interval = 0;
        positions.into_iter().map(move |v| self.sample(v, &mut interval))
    }

    pub(crate) fn sample(self, v: f64, interval: &mut usize) -> Result<Color, RuntimeError> {
        let n = self.0;
        let last = n.labels.len() - 1;
        if last == 0 || v <= n.labels[0] {
            return Ok(literal_color(&n.outputs[0]));
        }
        if v >= n.labels[last] {
            return Ok(literal_color(&n.outputs[last]));
        }
        if !(n.labels[*interval] <= v && v < n.labels[*interval + 1]) {
            *interval = lower_stop_index(&n.labels, v, &n.key)?;
        }
        let i = *interval;
        let t = n.factor(v, i);
        Ok(match &n.colors {
            ColorStops::Converted(c) => Color::interpolate_components(c[i], c[i + 1], t, n.space),
            ColorStops::Rgb => {
                Color::interpolate(&literal_color(&n.outputs[i]), &literal_color(&n.outputs[i + 1]), t, ColorSpace::Rgb)
            }
            ColorStops::Other => unreachable!(),
        })
    }
}

impl InterpolateNode {
    pub(super) fn evaluate(&self, ty: &Type, ctx: &TreeContext) -> EvalResult {
        let last = self.labels.len() - 1;
        if last == 0 {
            return self.outputs[0].eval(ctx);
        }
        let input = self.input.eval_number(ctx)?;
        if input <= self.labels[0] {
            return self.outputs[0].eval(ctx);
        }
        if input >= self.labels[last] {
            return self.outputs[last].eval(ctx);
        }
        if let Some(ramp) = self.color_ramp() {
            return ramp.sample(input, &mut 0).map(Value::color);
        }
        let interval = lower_stop_index(&self.labels, input, &self.key)?;
        let factor = self.factor(input, interval);
        let lower = self.outputs[interval].eval(ctx)?;
        let upper = self.outputs[interval + 1].eval(ctx)?;
        blend_stop_outputs(ty, self.space, &lower, &upper, factor, &self.key)
    }

    pub(crate) fn factor(&self, input: f64, interval: usize) -> f64 {
        let lower = self.labels[interval];
        let upper = self.labels[interval + 1];
        if let Interpolation::Exponential(base) = self.interpolation
            && let Some(denominators) = &self.exponential_denominators
        {
            return (math::powf(base, input - lower) - 1.0) / denominators[interval];
        }
        self.interpolation.factor(input, lower, upper)
    }

    pub fn color_ramp(&self) -> Option<ColorRamp<'_>> {
        (!matches!(self.colors, ColorStops::Other)).then_some(ColorRamp(self))
    }
}

pub(super) fn lower_stop_index(labels: &[f64], input: f64, key: &str) -> Result<usize, RuntimeError> {
    if input.is_nan() {
        return Err(runtime_error("Input is not a number.", key));
    }
    Ok(labels.partition_point(|&label| label <= input).saturating_sub(1))
}

pub(crate) fn lerp_number(lower: f64, upper: f64, t: f64) -> f64 {
    lower + t * (upper - lower)
}

pub(crate) fn lerp_padding(lower: &[f64; 4], upper: &[f64; 4], t: f64) -> [f64; 4] {
    core::array::from_fn(|i| lerp_number(lower[i], upper[i], t))
}

fn blend_stop_outputs(ty: &Type, space: ColorSpace, lower: &Value, upper: &Value, t: f64, key: &str) -> EvalResult {
    let lerp = |a, b| lerp_number(a, b, t);
    let lerp_arr = |a: &[f64], b: &[f64]| -> Arc<[f64]> {
        a.iter().enumerate().map(|(i, &x)| lerp(x, b.get(i).copied().unwrap_or(f64::NAN))).collect()
    };
    Ok(match (ty, lower, upper) {
        (Type::Number, Value::Number(a), Value::Number(b)) => Value::Number(lerp(*a, *b)),
        (Type::Color, Value::Color(a), Value::Color(b)) => Value::color(Color::interpolate(a, b, t, space)),
        (Type::Padding, Value::Padding(a), Value::Padding(b)) => Value::padding(lerp_padding(a, b, t)),
        (Type::NumberArray, Value::NumberArray(a), Value::NumberArray(b)) => Value::NumberArray(lerp_arr(a, b)),
        (Type::ColorArray, Value::ColorArray(lower), Value::ColorArray(upper)) => {
            if lower.len() != upper.len() {
                return Err(runtime_error(
                    format!(
                        "Color array interpolation requires equal lengths. Found {} at the lower stop and {} at the upper stop.",
                        lower.len(),
                        upper.len()
                    ),
                    key,
                ));
            }
            Value::ColorArray(lower.iter().zip(upper.iter()).map(|(a, b)| Color::interpolate(a, b, t, space)).collect())
        }
        (
            Type::VariableAnchorOffsetCollection,
            Value::VariableAnchorOffsetCollection(lower),
            Value::VariableAnchorOffsetCollection(upper),
        ) => {
            let (lower_pairs, lower_remainder) = lower.as_chunks::<2>();
            let (upper_pairs, upper_remainder) = upper.as_chunks::<2>();
            if !lower_remainder.is_empty() || !upper_remainder.is_empty() {
                return Err(runtime_error(
                    "Each anchor in an interpolation stop must have a corresponding offset.",
                    key,
                ));
            }
            if lower_pairs.len() != upper_pairs.len() {
                return Err(runtime_error(
                    format!(
                        "Anchor offset interpolation requires equal numbers of anchors. The lower stop has {} and the upper stop has {}.",
                        lower_pairs.len(),
                        upper_pairs.len(),
                    ),
                    key,
                ));
            }
            let mut blended = Vec::with_capacity(lower.len());
            let coordinates = |offset: &Value| match offset {
                Value::Array(items) => {
                    core::array::from_fn(|i| items.get(i).and_then(Value::as_f64).unwrap_or(f64::NAN))
                }
                _ => [f64::NAN; 2],
            };
            for (index, ([lower_anchor, lower_offset], [upper_anchor, upper_offset])) in
                lower_pairs.iter().zip(upper_pairs).enumerate()
            {
                if !lower_anchor.strict_eq(upper_anchor) {
                    return Err(runtime_error(
                        format!(
                            "Anchor pair {} must name the same anchor at both stops. The lower stop has '{}' and the upper stop has '{}'.",
                            index + 1,
                            lower_anchor.to_js_string(),
                            upper_anchor.to_js_string(),
                        ),
                        key,
                    ));
                }
                let from = coordinates(lower_offset);
                let to = coordinates(upper_offset);
                let offset = (0..2).map(|axis| Value::Number(lerp(from[axis], to[axis]))).collect();
                blended.extend([lower_anchor.clone(), Value::Array(offset)]);
            }
            Value::VariableAnchorOffsetCollection(blended.into())
        }
        (Type::Array(..), Value::Array(a), Value::Array(b)) => Value::Array(
            a.iter()
                .enumerate()
                .map(|(i, x)| {
                    Value::Number(lerp(
                        x.as_f64().unwrap_or(f64::NAN),
                        b.get(i).and_then(Value::as_f64).unwrap_or(f64::NAN),
                    ))
                })
                .collect(),
        ),
        (Type::ProjectionDefinition, a, b) => {
            let s = |v: &Value| v.as_str().map_or_else(|| v.to_js_string(), str::to_string);
            Value::ProjectionDefinition(Arc::new(ProjectionDefinition { from: s(a), to: s(b), transition: t }))
        }
        _ => Value::Null,
    })
}

fn exponential_interpolation(input: f64, base: f64, lower: f64, upper: f64) -> f64 {
    let difference = upper - lower;
    let progress = input - lower;
    if difference == 0.0 {
        0.0
    } else if base == 1.0 {
        progress / difference
    } else {
        (math::powf(base, progress) - 1.0) / (math::powf(base, difference) - 1.0)
    }
}

/// Recover the curve parameter from its x coordinate and read the corresponding y coordinate. The solver follows `@mapbox/unitbezier`.
fn unit_bezier(p1x: f64, p1y: f64, p2x: f64, p2y: f64, x: f64) -> f64 {
    let cx = 3.0 * p1x;
    let bx = 3.0 * (p2x - p1x) - cx;
    let ax = 1.0 - cx - bx;
    let cy = 3.0 * p1y;
    let by = 3.0 * (p2y - p1y) - cy;
    let ay = 1.0 - cy - by;
    let sample_x = |t: f64| ((ax * t + bx) * t + cx) * t;
    let sample_y = |t: f64| ((ay * t + by) * t + cy) * t;
    let deriv_x = |t: f64| (3.0 * ax * t + 2.0 * bx) * t + cx;
    let solve_curve_x = |x: f64| {
        let epsilon = 1e-6;
        if x < 0.0 {
            return 0.0;
        }
        if x > 1.0 {
            return 1.0;
        }
        let mut t = x;
        for _ in 0..8 {
            let x2 = sample_x(t) - x;
            if x2.abs() < epsilon {
                return t;
            }
            let d2 = deriv_x(t);
            if d2.abs() < 1e-6 {
                break;
            }
            t -= x2 / d2;
        }
        let (mut t0, mut t1) = (0.0, 1.0);
        t = x;
        for _ in 0..20 {
            let x2 = sample_x(t);
            if (x2 - x).abs() < epsilon {
                break;
            }
            if x > x2 {
                t0 = t;
            } else {
                t1 = t;
            }
            t = (t1 - t0) * 0.5 + t0;
        }
        t
    };
    sample_y(solve_curve_x(x))
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Corrupt, Reader, Result, Wire, Writer};
    variants!(Interpolation {
        0 => Linear,
        1 => Exponential(a),
        2 => CubicBezier(a),
    });

    variants!(ColorStops {
        0 => Other,
        1 => Rgb,
        2 => Converted(a),
    });

    impl Wire for InterpolateNode {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.colors)?;
            w.put(&self.space)?;
            w.put(&self.interpolation)?;
            w.put(&self.input)?;
            w.put(&self.labels)?;
            w.put(&self.outputs)?;
            w.put(&self.key)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let colors = r.get()?;
            let space = r.get()?;
            let interpolation = r.get::<Interpolation>()?;
            let input = r.get()?;
            let labels = r.get::<Vec<f64>>()?;
            let outputs = r.get::<Vec<Expr>>()?;
            if labels.is_empty()
                || labels.len() != outputs.len()
                || matches!(&colors,ColorStops::Converted(v) if v.len()!=labels.len())
            {
                return Err(Corrupt);
            }
            let exponential_denominators = interpolation.exponential_denominators(&labels);
            Ok(Self { colors, space, interpolation, exponential_denominators, input, labels, outputs, key: r.get()? })
        }
    }
}
