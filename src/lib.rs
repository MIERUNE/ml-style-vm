#![forbid(unsafe_code)]
#![cfg_attr(not(any(feature = "std", test)), no_std)]

//! Parse MapLibre styles and evaluate their typed expressions.
//!
//! Use [`style::Style`] for a complete style or [`style::StyleCompiler`] to reuse programs across revisions.
//! For a single expression, compile the JSON once and supply an [`EvalContext`] for each evaluation.
//!
//! ```
//! use ml_style_vm::{EvalContext, compile_expression};
//! use serde_json::json;
//!
//! let expr = compile_expression(&json!(["+", ["zoom"], 1]), &json!({"type": "number"}), None)?;
//! assert_eq!(expr.evaluate(&EvalContext::at_zoom(12.)).as_f64(), Some(13.));
//! # Ok::<(), ml_style_vm::ParseErrors>(())
//! ```
//!
//! [`Expression::evaluate`] applies the default on failure. [`Expression::try_evaluate`]
//! returns the runtime error. See [`analysis`] for input dependencies and [`plan`]
//! for evaluating batches of filters and properties.
//!
//! Disable default features to use `no_std` with `alloc`. The target must support
//! pointer-width atomics, and the application must supply a global allocator.

#[cfg_attr(not(any(feature = "std", test)), macro_use)]
extern crate alloc;

// Cargo cannot select dependencies on the absence of a feature. These
// backends are required by the same package when built without std.
#[cfg(feature = "std")]
use {libm as _, spin as _};

#[cfg(feature = "std")]
use core::primitive::f64 as math;
#[cfg(not(feature = "std"))]
mod math;
mod sync;

// Run the Markdown examples without making the guides part of the public rustdoc.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeExamples;

#[cfg(doctest)]
#[doc = include_str!("../docs/usage.md")]
struct UsageExamples;

#[cfg(doctest)]
#[doc = include_str!("../docs/style-tools.md")]
struct StyleToolsExamples;

#[cfg(feature = "archive")]
#[macro_use]
pub mod archive;
mod classification;
pub mod color;
mod compiler;
mod constraints;
mod dependencies;
mod errors;
#[cfg(feature = "internal-filter-profile")]
#[doc(hidden)]
pub mod filter_profile;
/// Reusable plans and worker-local scans for filters, properties and layers.
///
/// Use [`plan::LayerPlan`] to visit matches and [`plan::FilterGroup`] to retain feature indices per layer.
pub mod plan {
    #[cfg(any(test, feature = "internal-testing"))]
    pub use crate::compiler::fused::{FilterBatch, FilterResult, FilterSet, FilterSlot};
    pub use crate::compiler::fused::{FilterPlan, FilterScan};
    pub use crate::style::batch::matcher::{FilterGroup, Matches};
    pub use crate::style::batch::property::columns::{PaintColumn, PaintComponent, PaintError, PaintScan};
    pub use crate::style::batch::{
        LayerPlan, LayerPlanError, LayerPlanErrorKind, LayerScan, PropertyPlan, PropertyScan, ScanError,
    };
}

/// Expression metadata and conservative constraints for selecting input data.
pub mod analysis {
    pub use crate::classification::ColorClassification;
    pub use crate::expr::EqualityKey;
    pub use crate::property::ZoomCurve;
    use alloc::vec::Vec;

    /// A required property comparison for a matching feature.
    #[derive(Debug, Clone, Copy)]
    #[non_exhaustive]
    pub struct FilterEquality<'a> {
        /// Feature property to look up.
        pub key: &'a str,
        /// Literal required by the equality.
        pub value: &'a crate::Value,
        /// Whether the equality alone determines the filter result.
        pub exact: bool,
    }

    /// Feature inputs sufficient to reuse a filter result at fixed globals and zoom.
    #[derive(Debug, Clone, PartialEq, Eq)]
    #[non_exhaustive]
    pub struct FilterInputs {
        /// Literal feature property reads in traversal order. Names can repeat.
        pub properties: Vec<alloc::sync::Arc<str>>,
        /// Whether to include the geometry type in the cache key.
        pub geometry_type: bool,
    }

    pub use crate::compiler::{ExecutionPath, ExpressionInfo};
    pub use crate::constraints::FilterConstraints;
    pub use crate::dependencies::{Dependencies, Scope};
    pub use crate::property_keys::{LayerGlobalStateKeys, PropertyKeys};
}

use analysis::{Dependencies, FilterConstraints, PropertyKeys};
pub use convert::{convert_function, convert_token_string};
pub use errors::{Errors, ParseErrors};
use function::LegacyFunction;
pub use intl::Collator;
/// Internal test and benchmark controls. Outside the crate's SemVer guarantees.
#[cfg(any(feature = "internal-verify-vm", feature = "internal-testing"))]
#[doc(hidden)]
pub mod internal_testing {
    pub use crate::compiler::counts;
    #[cfg(feature = "internal-testing")]
    pub use crate::compiler::{
        Backend, MODE, VM_ENABLED, backend,
        fused::{FILTERS, FUSION},
        tile_inputs::STRATEGY,
    };
    #[cfg(feature = "internal-testing")]
    pub use crate::style::batch::matcher::columnar::MODE as COLUMNAR_MODE;
    #[cfg(feature = "internal-testing")]
    pub use crate::style::batch::matcher::{Matcher, MatcherError, MatcherScan};
    #[cfg(feature = "internal-testing")]
    pub use crate::style::batch::property::columns::{
        BenchPaintScan as PaintScan, PaintColumn, PaintComponent, PaintMode, write_paint_columns, write_paint_rows,
    };
}
mod compound;
mod convert;
mod expr;
mod filter;
mod function;
mod geometry;
mod global_state;
pub mod spatial;
pub use global_state::GlobalState;
#[doc(hidden)]
mod hash;
mod intl;
mod spec;
use spec::Spec;

macro_rules! property_enum {
    ($name:ident { $($variant:ident => $value:literal,)* }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        #[doc = concat!("Allowed Style Spec values for `", stringify!($name), "`.")]
        pub enum $name { $(#[doc = concat!("`", $value, "`")] $variant,)* }

        impl $name {
            /// Parse an exact Style Spec string, returning `None` for unknown values.
            pub fn parse(value: &str) -> Option<Self> {
                match value {
                    $($value => Some(Self::$variant),)*
                    _ => None,
                }
            }

            /// Return the spelling used in style JSON.
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $value,)* }
            }
        }
    };
}

mod keys;
mod parse;
mod property;
mod property_keys;
pub mod source;
pub mod style;
mod types;
pub mod value;

/// JavaScript number conversions shared by style expressions and GL JS rendering code.
///
/// ```
/// use ml_style_vm::js;
/// assert_eq!(js::round(-2.5), -2.0);
/// assert_eq!(js::number_to_string(1e-7), "1e-7");
/// ```
pub mod js {
    pub use crate::value::number::{js_number_to_string as number_to_string, js_round as round};
}

pub use expr::{
    CanonicalTileId, ColorRamp, Environment, EvalContext, Feature, GeometryType, Globals, Interpolation,
    MAX_BOUND_BYTES, MAX_BUILT_STRING, MAX_SPLIT_PARTS, Properties, PropertyRef, PropertyString, RuntimeError,
    TagRange, TagTable, TagValue,
};
pub use filter::{compile_filter, compile_filter_str};
pub use parse::ParseError;
pub use property::PropertyValue;
pub use value::{Object, Value};

use alloc::string::{String, ToString};
use alloc::sync::Arc;
use alloc::vec::Vec;
use expr::{Expr, Node};
use parse::{Annotation, ParseCtx};
use serde_json::Value as J;
pub use types::Type;

/// Classifies an expression by its use of feature data and zoom.
/// Other inputs, such as dynamic global state and available images, can vary
/// even for [`Kind::Constant`]. See [`Expression::dependencies`] for the full set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Reads neither feature data nor zoom.
    Constant,
    /// Reads feature data without reading zoom.
    Source,
    /// Reads zoom without reading feature data.
    Camera,
    /// Reads both feature data and zoom.
    Composite,
}

/// A type-checked expression with metadata and a default result.
///
/// The compiler derives [`Self::kind`], [`Self::zoom_stops`] and [`Self::interpolation`]
/// from the expression. These values are read-only.
///
/// ```compile_fail
/// fn change_kind(expr: &mut ml_style_vm::Expression) {
///     expr.kind = ml_style_vm::Kind::Constant;
/// }
/// ```
#[derive(Debug, Clone)]
pub struct Expression {
    zoom_programs: compiler::zoom::ZoomPrograms,
    compiled: Option<alloc::sync::Arc<compiler::Program>>,
    label: Option<Arc<compiler::label::Label>>,
    expr: Expr,
    kind: Kind,
    dependencies: Dependencies,
    single_zoom_read: bool,
    zoom_stops: Vec<f64>,
    interpolation: Option<Interpolation>,
    default: Value,
    enum_values: Option<spec::EnumValues>,
    global_state: Option<alloc::sync::Arc<Object>>,
    dynamic_defaults: Option<Arc<Object>>,
}

mod compile;
#[cfg(test)]
use compile::expected_type;
mod scan;
use compile::{
    CAMERA_FILTER_ERROR, MAX_JSON_DEPTH, check_depth, check_expression_depth, compile_bounded, compile_with_spec,
    create, create_filter_with_state, decode_property_value, fits_depth, spec_default, state_from_json,
};
pub use compile::{
    compile_expression, compile_expression_str, compile_filter_expression, compile_filter_expression_str,
    compile_property_expression, compile_property_expression_str, is_expression,
};
pub use scan::ExpressionScan;
use scan::PreparedBindings;
use scan::PreparedExpression;

impl Expression {
    /// Classification by feature and zoom only. See [`Self::dependencies`] for other inputs.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// Zoom thresholds declared by the outer curve, in ascending order.
    pub fn zoom_stops(&self) -> &[f64] {
        &self.zoom_stops
    }

    /// Interpolation method of the outer zoom curve, if present.
    pub fn interpolation(&self) -> Option<Interpolation> {
        self.interpolation
    }

    /// The tree-walking evaluator alone, bypassing any compiled program: the reference that
    /// tests compare the compiled programs with.
    #[cfg(feature = "internal-testing")]
    #[doc(hidden)]
    pub fn evaluate_tree(&self, ctx: &EvalContext) -> Result<Value, RuntimeError> {
        self.check_enum(self.eval_tree(ctx))
    }

    /// Identify a property equality required for this filter to match.
    ///
    /// Read a missing property as [`Value::Null`] and compare with
    /// [`Value::strict_eq`]. A mismatch rules out the feature. A match suffices
    /// only when [`exact`](analysis::FilterEquality::exact) is true. Otherwise
    /// evaluate the full filter to check the remaining conditions.
    ///
    /// `None` means no such condition was inferred. For example, a truthy
    /// default can make the filter match after a runtime error.
    pub fn filter_equality(&self) -> Option<analysis::FilterEquality<'_>> {
        if self.default.is_truthy() {
            return None;
        }
        fn equality(expr: &Expr) -> Option<(&str, &Value)> {
            let (key, value) = match &expr.node {
                Node::Compound { name, args, .. } if *name == "all" => return args.iter().find_map(equality),
                Node::Compound { name, args, .. } if *name == "filter-==" => (&args[0], &args[1]),
                Node::Comparison { op: expr::CmpOp::Eq, lhs, rhs, collator: None, .. } => {
                    let (get, value) = if matches!(lhs.node, Node::Literal(_)) { (rhs, lhs) } else { (lhs, rhs) };
                    let Node::Compound { name, args, .. } = &get.node else { return None };
                    if *name != "get" || args.len() != 1 {
                        return None;
                    }
                    (&args[0], value.as_ref())
                }
                _ => return None,
            };
            match (&key.node, &value.node) {
                (Node::Literal(Value::String(key)), Node::Literal(value)) => Some((key, value)),
                _ => None,
            }
        }
        let (key, value) = equality(&self.expr)?;
        Some(analysis::FilterEquality { key, value, exact: self.expr.compound_name() != Some("all") })
    }

    /// Find the properties and geometry type that may influence the filter result.
    ///
    /// Reuse results only for the same filter at fixed globals (including
    /// global state) and filter zoom. Include geometry type when requested.
    /// Preserve property presence, type and value, including the sign of zero
    /// and the identity of arrays and objects. For example, `has` distinguishes
    /// missing properties from null, and division distinguishes signed zeros.
    ///
    /// Returns `None` when these inputs cannot
    /// identify a result, including when a host callback may change between calls.
    pub fn filter_inputs(&self) -> Option<analysis::FilterInputs> {
        use Dependencies as D;
        if self.dependencies.intersects(
            D::FEATURE_ID
                | D::HOST_CALLBACKS
                | D::FEATURE_STATE
                | D::GEOMETRY
                | D::ACCUMULATED
                | D::LINE_PROGRESS
                | D::HEATMAP_DENSITY
                | D::ELEVATION,
        ) {
            return None;
        }
        let mut keys = Vec::new();
        self.visit_property_keys(&mut |key| keys.push(key.clone()))?;
        Some(analysis::FilterInputs { properties: keys, geometry_type: self.dependencies.contains(D::GEOMETRY_TYPE) })
    }

    /// Whether changing the feature or its state leaves the result unchanged.
    pub fn is_feature_constant(&self) -> bool {
        matches!(self.kind, Kind::Constant | Kind::Camera)
    }

    /// Inputs the caller may need to supply when evaluating this expression.
    /// Global state bound during compilation is excluded.
    pub fn dependencies(&self) -> Dependencies {
        self.dependencies
    }

    /// True if no external evaluation inputs are required. Evaluation may still fail
    /// or construct new values with observable object identity.
    pub fn is_input_independent(&self) -> bool {
        self.dependencies.is_empty()
    }

    /// Whether evaluation can reach a spatial operator that needs a host.
    pub fn needs_geometry(&self) -> bool {
        self.dependencies.contains(Dependencies::GEOMETRY)
    }

    /// Whether the expression can be evaluated independently of zoom.
    pub fn is_zoom_constant(&self) -> bool {
        matches!(self.kind, Kind::Constant | Kind::Source)
    }

    /// Whether the expression reads per-feature state. Dynamic global state is tracked separately.
    pub fn is_feature_state_dependent(&self) -> bool {
        self.dependencies.contains(Dependencies::FEATURE_STATE)
    }

    /// Test the outermost node, as GL JS does for line gradients.
    /// A `step` inside `let` or `coalesce` returns false even when it supplies zoom stops.
    pub fn is_step(&self) -> bool {
        matches!(self.expr.node, Node::Step { .. })
    }

    /// Return the Style Spec spelling of the expression's output type.
    pub fn type_name(&self) -> String {
        self.expr.ty.to_string()
    }

    // A binding belongs to this expression, even when the caller reuses the context.
    fn with_bound_state<T>(&self, ctx: &EvalContext, evaluate: impl FnOnce(&EvalContext) -> T) -> T {
        if let Some(state) = &self.global_state
            && !ctx.environment.globals.global_state.as_ref().is_some_and(|s| Arc::ptr_eq(&s.0, state))
        {
            return evaluate(&ctx.clone().with_global_state(GlobalState(state.clone())));
        }
        if let Some(defaults) = &self.dynamic_defaults {
            let mut local = ctx.clone();
            local.environment.globals.state_defaults = Some(defaults.clone());
            return evaluate(&local);
        }
        evaluate(ctx)
    }

    fn eval_tree(&self, ctx: &EvalContext) -> expr::EvalResult {
        self.eval_tree_with_row(ctx, None)
    }

    fn eval_tree_with_row(&self, ctx: &EvalContext, row: Option<&spatial::SpatialRow>) -> expr::EvalResult {
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.tree_evals += 1);
        self.eval_tree_inner(ctx, row)
    }

    #[cfg(feature = "internal-verify-vm")]
    pub(crate) fn eval_tree_reference(&self, ctx: &EvalContext) -> expr::EvalResult {
        self.eval_tree_inner(ctx, None)
    }

    fn eval_tree_inner(&self, ctx: &EvalContext, row: Option<&spatial::SpatialRow>) -> expr::EvalResult {
        self.with_bound_state(ctx, |ctx| {
            let mut tree = crate::expr::TreeContext::new(ctx);
            tree.spatial = row;
            self.expr.eval(&tree)
        })
    }

    /// Return the raw evaluation result, including null or NaN, or a runtime error.
    /// Use [`Self::evaluate`] to apply property defaults.
    pub fn try_evaluate(&self, ctx: &EvalContext) -> Result<Value, RuntimeError> {
        self.check_enum(self.evaluate_raw(ctx))
    }

    fn check_enum(&self, result: expr::EvalResult) -> expr::EvalResult {
        if let (Some(values), Ok(Value::String(name))) = (&self.enum_values, &result)
            && !values.contains(name)
        {
            let quote = |s: &str| serde_json::to_string(s).expect("strings serialize to JSON");
            let options = values.iter().map(quote).collect::<Vec<_>>().join(", ");
            let found = quote(name);
            return Err(RuntimeError {
                path: String::new(),
                message: format!("Expected value to be one of {options}, but found {found} instead."),
            });
        }
        result
    }

    fn evaluate_raw(&self, ctx: &EvalContext) -> expr::EvalResult {
        if let Some(label) = &self.label {
            return compiler::dispatch_label(self, label, ctx).unwrap_or_else(|| self.eval_tree(ctx));
        }
        // The compiled program already embeds bound globals. Only a tree
        // evaluation needs to overlay them on the caller's context.
        match compiler::dispatch(self, ctx) {
            Some(v) => Ok(v),
            None => self.eval_tree(ctx),
        }
    }

    /// Substitute the property's default if evaluation yields null, NaN or an error.
    /// For parallel MVT evaluation, use [`Self::scan`] once per worker to avoid dictionary contention.
    pub fn evaluate(&self, ctx: &EvalContext) -> Value {
        self.with_default(self.evaluate_raw(ctx))
    }

    fn with_default(&self, result: expr::EvalResult) -> Value {
        match result {
            Ok(Value::Null) | Err(_) => self.default.clone(),
            Ok(Value::Number(n)) if n.is_nan() => self.default.clone(),
            Ok(Value::String(s)) if self.enum_values.as_ref().is_some_and(|values| !values.contains(&s)) => {
                self.default.clone()
            }
            Ok(v) => v,
        }
    }

    /// Return the effective color by value, including any property default.
    /// Returns `None` for a non-color result. Fixed color ramps avoid allocating
    /// a shared handle for the interpolated color.
    pub fn evaluate_color(&self, ctx: &EvalContext) -> Option<color::Color> {
        if let Some(program) = &self.compiled
            && let Some(color) = program.evaluate_color(ctx, self.dynamic_defaults.as_deref())
        {
            #[cfg(feature = "internal-verify-vm")]
            assert_eq!(Some(color), self.eval_tree_reference(ctx).unwrap().copied_color());
            return Some(color);
        }
        if let Some(ramp) = self.color_ramp() {
            return self.with_bound_state(ctx, |ctx| ramp.evaluate(ctx)).ok().or_else(|| self.default.copied_color());
        }
        self.evaluate(ctx).copied_color()
    }

    /// Borrow the color ramp of a top-level interpolation with literal color stops.
    /// Sampling supplies the interpolation input directly and skips its input expression.
    ///
    /// ```
    /// use ml_style_vm::compile_expression;
    /// use serde_json::json;
    /// let input = json!(["interpolate-lab", ["linear"], ["elevation"], 0, "blue", 800, "red"]);
    /// let expr = compile_expression(&input, &json!({"type":"color"}), None).unwrap();
    /// let ramp = expr.color_ramp().unwrap();
    /// let colors = ramp.samples([0., 400., 800.]).collect::<Result<Vec<_>, _>>().unwrap();
    /// assert_eq!(colors.len(), 3);
    /// ```
    pub fn color_ramp(&self) -> Option<ColorRamp<'_>> {
        let Node::Interpolate(n) = &self.expr.node else { return None };
        n.color_ramp()
    }

    /// Read the input thresholds of the outer interpolation, which need not use zoom.
    pub fn interpolate_labels(&self) -> Option<&[f64]> {
        match &self.expr.node {
            Node::Interpolate(n) => Some(&n.labels),
            _ => None,
        }
    }

    /// Weight of the upper zoom stop, or zero when the expression has no interpolation curve.
    pub fn interpolation_factor(&self, input: f64, lower: f64, upper: f64) -> f64 {
        self.interpolation.map_or(0.0, |i| i.factor(input, lower, upper))
    }
}

#[cfg(feature = "archive")]
variants!(Kind {
    0 => Constant,
    1 => Source,
    2 => Camera,
    3 => Composite,
});

#[cfg(feature = "archive")]
record!(Expression {
    compiled,
    label,
    expr,
    kind,
    dependencies,
    single_zoom_read,
    zoom_stops,
    interpolation,
    default,
    enum_values,
    global_state,
    dynamic_defaults,
} skip { zoom_programs });
