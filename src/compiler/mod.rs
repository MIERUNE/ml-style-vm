//! Lower checked expressions to portable bytecode. Unsupported expressions and
//! failed runtime guards fall back to the original evaluator.
use super::{
    EvalContext, Expr, Interpolation, Node, Object, Type, Value,
    expr::{Cases, CmpOp, MAX_INLINE_ITEMS},
};
use crate::GeometryType;
use crate::compound::Unary;
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
#[cfg(any(test, feature = "internal-testing", feature = "internal-verify-vm"))]
use core::cell::Cell;
mod bytecode;
#[cfg(feature = "archive")]
pub(crate) use bytecode::Tape;
mod color_match;
pub(crate) use color_match::{Palette, ScanColors};
mod cse;
#[cfg(feature = "internal-filter-profile")]
pub(crate) mod diagnostics;
mod function;
pub mod fused;
mod input;
mod ir;
pub(super) mod label;
mod lower;
pub(super) mod tile_inputs;
pub(super) mod zoom;

use function::*;
use input::*;
use ir::*;
use lower::*;

#[cfg(any(test, feature = "internal-testing", feature = "internal-verify-vm"))]
thread_local! {
    // Read only at construction. 0 = AST, 1 = compiled.
    #[cfg(any(test, feature = "internal-testing"))]
    #[doc(hidden)]
    pub static MODE: Cell<u8> = const {Cell::new(1)};
    #[cfg(any(test, feature = "internal-testing"))]
    #[doc(hidden)]
    pub static VM_ENABLED: Cell<bool> = const { Cell::new(true) };
    static COUNTS: Cell<[usize;5]> = const {Cell::new([0;5])};
}
/// Read and reset the counters for compilation attempts, lowered programs, evaluation attempts, fast results and fallbacks.
#[cfg(any(test, feature = "internal-testing", feature = "internal-verify-vm"))]
#[doc(hidden)]
pub fn counts() -> [usize; 5] {
    COUNTS.replace([0; 5])
}
fn count(_index: usize) {
    #[cfg(any(test, feature = "internal-testing", feature = "internal-verify-vm"))]
    {
        let mut a = COUNTS.get();
        a[_index] += 1;
        COUNTS.set(a);
    }
}

const MAX_OPS: usize = 1024;

fn mode() -> u8 {
    #[cfg(any(test, feature = "internal-testing"))]
    return MODE.get();
    #[cfg(not(any(test, feature = "internal-testing")))]
    1
}

/// Backend selected at compilation, for tests and benchmarks only.
#[cfg(any(test, feature = "internal-testing"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Backend {
    /// Return a literal value directly.
    Literal,
    /// Execute bytecode.
    Vm {
        /// Number of instructions in the compiled program.
        instructions: usize,
    },
    /// Walk the lowered intermediate representation.
    Ir,
    /// Use the specialized label or image name evaluator.
    Label,
    /// Walk the original expression tree.
    Ast,
}

/// Inspect the original backend before zoom specialization and runtime fallback.
#[cfg(any(test, feature = "internal-testing"))]
pub fn backend(expression: &crate::Expression) -> Backend {
    match expression.compiled.as_deref().map(|p| &p.function.code) {
        Some(Code::Bytecode(vm)) => Backend::Vm { instructions: vm.instruction_count() },
        Some(Code::Tree(..)) => Backend::Ir,
        None if matches!(expression.expr.node, Node::Literal(_)) => Backend::Literal,
        None if expression.label.is_some() => Backend::Label,
        None => Backend::Ast,
    }
}

/// Static execution plan chosen at compile time.
///
/// The plan describes the expression before runtime fallbacks, zoom
/// specialization and result caching. A `Compiled` expression can still fall
/// back to the interpreter at runtime, for example when an input fails a type
/// check, so the plan does not guarantee a faster evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ExecutionPath {
    /// The result is a constant and evaluation returns it directly.
    Constant,
    /// The expression has a compiled program for its common inputs.
    Compiled,
    /// The expression is evaluated by walking the expression tree.
    Interpreted,
}

/// Static metadata for one expression. Inspection never executes it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ExpressionInfo {
    /// Name of the inferred output type.
    pub result_type: String,
    /// Static execution plan before runtime fallbacks.
    pub execution: ExecutionPath,
    /// Inputs that any branch may read.
    pub dependencies: crate::Dependencies,
    /// Feature property names that may be accessed.
    pub properties: crate::PropertyKeys,
    /// Zoom breakpoints in the outer curve, empty if absent.
    pub zoom_stops: Vec<f64>,
}

impl crate::Expression {
    /// Inspect the static plan and potential inputs before zoom specialization or batching.
    ///
    /// The plan records a constant only when compilation produced a literal.
    /// A compiled expression can fall back to the interpreter for individual
    /// inputs. The plan neither predicts execution time nor tracks runtime fallbacks.
    pub fn explain(&self) -> ExpressionInfo {
        let execution = match self.compiled.as_deref() {
            Some(_) => ExecutionPath::Compiled,
            None if matches!(self.expr.node, Node::Literal(_)) => ExecutionPath::Constant,
            None if self.label.is_some() => ExecutionPath::Compiled,
            None => ExecutionPath::Interpreted,
        };
        ExpressionInfo {
            result_type: self.type_name(),
            execution,
            dependencies: self.dependencies(),
            properties: self.property_keys(),
            zoom_stops: self.zoom_stops.clone(),
        }
    }
}

pub(super) struct Program {
    inputs: InputLayout,
    kind: ResultKind,
    ramp: Option<color_match::Ramp>,
    function: Function,
}
impl core::fmt::Debug for Program {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Program").field("fields", &self.inputs.fields).field("kind", &self.kind).finish()
    }
}
impl Program {
    pub(super) fn palette(&self, zoom: f64) -> Option<Arc<[Arc<crate::color::Color>]>> {
        self.ramp.as_ref()?.palette(zoom)
    }

    pub(super) fn build(e: &Expr, state: Option<&Arc<Object>>) -> Option<Arc<Self>> {
        Self::build_at(e, state, None)
    }
    pub(super) fn build_at(e: &Expr, state: Option<&Arc<Object>>, zoom: Option<f64>) -> Option<Arc<Self>> {
        if mode() == 0 || matches!(e.node, Node::Literal(_)) {
            return None;
        }
        count(0);
        let kind = match e.ty {
            Type::Number => Number,
            Type::Boolean => Boolean,
            Type::Color | Type::String | Type::Array(..) | Type::NumberArray => Choice,
            Type::ResolvedImage => Image,
            _ => return None,
        };
        let arena = Arena::default();
        let mut inputs = InputLayout::default();
        // Convert a standalone property once, including numeric strings.
        // Nested expressions and fused programs keep the numeric guard
        // so they can share the original property slot.
        if kind == Number
            && let Node::Coercion { args, .. } = &e.node
            && let [arg, fallback] = args.as_slice()
            && let Some(InputSource::Field(InputField::Property(key))) = get(arg)
            && let Some(Value::Number(n)) = literal(fallback)
        {
            let x = arena.data(inputs.transform(key, InputTransform::Number)?);
            let ir = arena.branch(arena.cmp(CmpOp::Eq, x, x), x, arena.lit(*n));
            return Self::finish(arena, inputs, kind, None, ir);
        }
        // Literal ramps consume a position. Matched ramps consume an arm
        // index and either the current zoom or a prepared palette.
        let mut lower = Lowering {
            arena: &arena,
            inputs: &mut inputs,
            state,
            on_error: None,
            filter_zoom: None,
            zoom,
            conditional: false,
        };
        let (ir, ramp) = match &e.node {
            Node::Interpolate(n) if e.ty == Type::Color && (zoom.is_none() || n.color_ramp().is_some()) => {
                lower.zoom = None;
                let (ir, ramp) = lower.color_ramp(n)?;
                (ir, Some(ramp))
            }
            _ => (lower.lower(e, kind)?, None),
        };
        debug_assert!(state.is_none() || !inputs.reads_dynamic_globals());
        Self::finish(arena, inputs, kind, ramp, ir)
    }
    fn finish(
        arena: Arena,
        inputs: InputLayout,
        kind: ResultKind,
        ramp: Option<color_match::Ramp>,
        ir: NodeId,
    ) -> Option<Arc<Self>> {
        // Camera expressions are evaluated once per layer, not per feature.
        if inputs.camera_only() {
            #[cfg(feature = "internal-filter-profile")]
            diagnostics::reject(diagnostics::Fallback::CameraOnly);
            return None;
        }
        // Frame construction calls the host before executing the bytecode.
        // Once that happens we cannot bail out to the tree and call it again.
        // Allow one context input after the raw fields, then only total
        // operations. Numeric choices must resolve to finite constants.
        if inputs.reads_supported_script()
            && (inputs.context_inputs.len() != 1
                || ramp.is_some()
                || (kind == Number && !inputs.fields.is_empty())
                || !arena.nodes().iter().all(|op| match op {
                    Op::Const(n) => n.is_finite(),
                    Op::Load(..) | Op::If(..) | Op::Binary(Bin::Compare(_), ..) => true,
                    _ => false,
                }))
        {
            return None;
        }
        let function = Function::build(arena, ir, &inputs, 0)?;
        count(1);
        Some(Arc::new(Self { inputs, kind, ramp, function }))
    }
    #[cfg(test)]
    pub(super) fn eval(&self, ctx: &EvalContext) -> Option<Value> {
        self.eval_with(ctx, ctx.environment.globals.zoom, Palette::Direct, None, None)
    }
    pub(super) fn evaluate_color(&self, ctx: &EvalContext, defaults: Option<&Object>) -> Option<crate::color::Color> {
        let ramp = self.ramp.as_ref()?;
        if ctx.input.is_none() && !self.inputs.uses_globals {
            return None;
        }
        let zoom = ctx.environment.globals.zoom;
        ramp.sample(zoom, self.eval_scalar(ctx, zoom, None, defaults)?)
    }

    pub(super) fn eval_number(&self, ctx: &EvalContext, defaults: Option<&Object>) -> Option<f64> {
        if ctx.input.is_none() && !self.inputs.uses_globals {
            return None;
        }
        match self.eval_with(ctx, ctx.environment.globals.zoom, Palette::Direct, None, defaults)? {
            Value::Number(x) => Some(x),
            _ => None,
        }
    }

    pub(super) fn eval_bool(&self, ctx: &EvalContext, defaults: Option<&Object>) -> Option<bool> {
        if ctx.input.is_none() && !self.inputs.uses_globals {
            return None;
        }
        match self.eval_with(ctx, ctx.environment.globals.zoom, Palette::Direct, None, defaults)? {
            Value::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub(super) fn eval_string(&self, ctx: &EvalContext, defaults: Option<&Object>) -> Option<Arc<str>> {
        if ctx.input.is_none() && !self.inputs.uses_globals {
            return None;
        }
        match self.eval_with(ctx, ctx.environment.globals.zoom, Palette::Direct, None, defaults)? {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    #[inline]
    fn eval_scalar(
        &self,
        ctx: &EvalContext,
        zoom_input: f64,
        local: Option<&mut tile_inputs::BoundDictionary>,
        defaults: Option<&Object>,
    ) -> Option<f64> {
        let props = ctx.properties();
        if let Some(x) = self.function.results.lookup(&self.inputs.binding, local.as_deref(), props) {
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|p| {
                p.string_lookups += 1;
                p.string_hits += 1;
            });
            Some(x)
        } else {
            let mut frame = [[0.; 2]; CAP];
            self.inputs.fill(local, zoom_input, ctx.geometry_type().map(GeometryType::as_str), props, &mut frame)?;
            self.inputs.fill_context(ctx, defaults, &mut frame)?;
            self.function.eval(&frame)
        }
    }

    #[cfg(feature = "internal-testing")]
    pub(crate) fn eval_paint(
        &self,
        ctx: &EvalContext,
        zoom_input: f64,
        palette: Option<&[Arc<crate::color::Color>]>,
        local: &mut tile_inputs::BoundDictionary,
        defaults: Option<&Object>,
    ) -> Option<PaintSample> {
        if ctx.input.is_none() && !self.inputs.uses_globals {
            return None;
        }
        count(2);
        let sample = self.eval_scalar(ctx, zoom_input, Some(local), defaults).and_then(|x| match self.kind {
            Number if !x.is_nan() => Some(PaintSample::Number(x)),
            Choice => {
                let rgba = match (palette, &self.ramp) {
                    (Some(colors), _) => colors.get(x as usize)?.premultiplied_rgba(),
                    (_, Some(ramp)) => ramp.sample(zoom_input, x)?.premultiplied_rgba(),
                    _ => self.inputs.literals.get(x as usize)?.as_color()?.premultiplied_rgba(),
                };
                Some(PaintSample::Color(rgba))
            }
            _ => None,
        });
        count(if sample.is_some() { 3 } else { 4 });
        sample
    }

    fn eval_with(
        &self,
        ctx: &EvalContext,
        zoom_input: f64,
        palette: Palette<'_>,
        local: Option<&mut tile_inputs::BoundDictionary>,
        defaults: Option<&Object>,
    ) -> Option<Value> {
        let x = self.eval_scalar(ctx, zoom_input, local, defaults)?;
        Some(match self.kind {
            Number => Value::Number(x),
            Boolean => Value::Bool(x != 0.),
            Image => match self.inputs.literals.get(x as usize)? {
                Value::String(name) => ctx.resolve_image(name.to_string()),
                value => value.clone(),
            },
            Choice => match (palette, &self.ramp) {
                (Palette::Prepared(colors), _) => Value::Color(colors.get(x as usize)?.clone()),
                (Palette::Scan(cache), Some(ramp)) => Value::Color(cache.sample(ramp, zoom_input, x)?),
                (Palette::Reuse(spare), Some(ramp)) => {
                    let color = ramp.sample(zoom_input, x)?;
                    if let Some(mut arc) = spare.take()
                        && let Some(dst) = Arc::get_mut(&mut arc)
                    {
                        *dst = color;
                        Value::Color(arc)
                    } else {
                        Value::color(color)
                    }
                }
                (_, Some(ramp)) => Value::color(ramp.sample(zoom_input, x)?),
                _ => self.inputs.literals.get(x as usize)?.clone(),
            },
        })
    }
}

#[cfg(feature = "internal-testing")]
pub(crate) enum PaintSample {
    Number(f64),
    Color([f64; 4]),
}

#[cfg(any(test, feature = "internal-verify-vm"))]
fn same_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.to_bits() == y.to_bits(),
        // Invalid interpolation can produce the same NaN channels on both paths.
        // Retain ordinary color equality and check the full representation for NaNs.
        (Value::Color(x), Value::Color(y)) => x == y || x.structural_eq(y),
        (Value::ResolvedImage(x), Value::ResolvedImage(y)) => x == y,
        (Value::NumberArray(x), Value::NumberArray(y)) => {
            x.iter().map(|v| v.to_bits()).eq(y.iter().map(|v| v.to_bits()))
        }
        _ => a.strict_eq(b),
    }
}

pub(super) fn dispatch(expression: &super::Expression, ctx: &EvalContext) -> Option<Value> {
    dispatch_local(expression, ctx, None, Palette::Direct)
}

pub(super) fn dispatch_local(
    expression: &super::Expression,
    ctx: &EvalContext,
    local: Option<&mut tile_inputs::BoundDictionary>,
    palette: Palette<'_>,
) -> Option<Value> {
    dispatch_with(expression, ctx, ctx.environment.globals.zoom, expression.compiled.as_deref(), palette, local)
}

// A caller or row cache may still own the previous label. Never copy it
// just to overwrite its contents or change a shared result.
pub(crate) fn refill_label(expression: &super::Expression, ctx: &EvalContext, previous: &mut Value) -> bool {
    let Value::Formatted(arc) = previous else { return false };
    let Some(label::Label::Sections(parts)) = expression.label.as_deref() else { return false };
    let Some(props) = ctx.properties() else { return false };
    let Some(out) = Arc::get_mut(arc) else { return false };
    if label::sections::refill(parts, props, out).is_none() {
        return false;
    }
    count(2);
    count(3);
    #[cfg(feature = "internal-filter-profile")]
    crate::filter_profile::update(|p| p.label_calls += 1);
    #[cfg(feature = "internal-verify-vm")]
    label::verify(arc, expression.eval_tree_reference(ctx).unwrap());
    true
}

// Keep label handling out of the hot VM dispatch path and Wasm dispatcher.
#[inline(never)]
pub(super) fn dispatch_label(
    expression: &super::Expression,
    label: &label::Label,
    ctx: &EvalContext,
) -> Option<crate::expr::EvalResult> {
    count(2);
    #[cfg(feature = "internal-filter-profile")]
    crate::filter_profile::update(|p| p.label_calls += 1);
    let defaults = expression.dynamic_defaults.as_deref();
    let run = |ctx: &EvalContext| expression.with_bound_state(ctx, |ctx| label.eval(&expression.expr, ctx, defaults));
    #[cfg(feature = "internal-verify-vm")]
    let result = with_reference_result(expression, ctx, run).map(|(actual, reference)| {
        match (&actual, &reference) {
            (Ok(Value::Formatted(f)), Ok(ref_val)) => label::verify(f, ref_val.clone()),
            (Ok(a), Ok(r)) => assert!(same_value(a, r), "{a:?} vs {r:?} {:?}", expression.expr),
            (Err(a), Err(r)) => assert_eq!(a, r, "label error mismatch {:?}", expression.expr),
            _ => panic!("label result mismatch: {actual:?} vs {reference:?} {:?}", expression.expr),
        }
        actual
    });
    #[cfg(not(feature = "internal-verify-vm"))]
    let result = run(ctx);
    count(if result.is_some() { 3 } else { 4 });
    result
}

pub(super) fn dispatch_with(
    expression: &super::Expression,
    ctx: &EvalContext,
    zoom_input: f64,
    program: Option<&Program>,
    palette: Palette<'_>,
    local: Option<&mut tile_inputs::BoundDictionary>,
) -> Option<Value> {
    if ctx.input.is_none() && !program?.inputs.uses_globals {
        return None;
    }
    count(2);
    let p = program?;
    let run = |ctx: &EvalContext| p.eval_with(ctx, zoom_input, palette, local, expression.dynamic_defaults.as_deref());
    #[cfg(feature = "internal-verify-vm")]
    let result = with_reference(expression, ctx, run).map(|(v, orig)| {
        assert!(same_value(&v, &orig), "{v:?} vs {orig:?} {:?}", expression.expr);
        v
    });
    #[cfg(not(feature = "internal-verify-vm"))]
    let result = run(ctx);
    count(if result.is_some() { 3 } else { 4 });
    result
}

// Compare scalar and paint evaluations with the tree without invoking a
// stateful host callback twice. Replay the results in the original order.
#[cfg(feature = "internal-verify-vm")]
pub(super) fn with_reference<T>(
    expression: &super::Expression,
    ctx: &EvalContext,
    run: impl FnOnce(&EvalContext) -> Option<T>,
) -> Option<(T, Value)> {
    with_reference_result(expression, ctx, run).map(|(v, orig)| (v, orig.unwrap()))
}

#[cfg(feature = "internal-verify-vm")]
fn with_reference_result<T>(
    expression: &super::Expression,
    ctx: &EvalContext,
    run: impl FnOnce(&EvalContext) -> Option<T>,
) -> Option<(T, crate::expr::EvalResult)> {
    let deps = expression.dependencies();
    let script = ctx.environment.supported_script.filter(|_| deps.contains(crate::Dependencies::SUPPORTED_SCRIPT));
    let image = ctx.environment.image_lookup.filter(|_| deps.contains(crate::Dependencies::AVAILABLE_IMAGES));
    if script.is_none() && image.is_none() {
        return Some((run(ctx)?, expression.eval_tree_reference(ctx)));
    }
    let observed = std::sync::Mutex::new(std::collections::VecDeque::new());
    let record = |kind, text: &str, ok| {
        observed.lock().unwrap().push_back((kind, text.to_string(), ok));
        ok
    };
    let ask_script = |s: &str| record("script", s, script.unwrap()(s));
    let ask_image = |s: &str| record("image", s, image.unwrap()(s));
    let mut vm_ctx = ctx.clone();
    if script.is_some() {
        vm_ctx.environment.supported_script = Some(&ask_script);
    }
    if image.is_some() {
        vm_ctx.environment.image_lookup = Some(&ask_image);
    }
    let Some(v) = run(&vm_ctx) else {
        assert!(observed.lock().unwrap().is_empty(), "VM bailed out after a host query");
        return None;
    };
    let replay = |kind, s: &str| {
        let (query, text, ok) = observed.lock().unwrap().pop_front().expect("missing VM host query");
        assert_eq!((query, text.as_str()), (kind, s), "VM and tree made different host queries");
        ok
    };
    let replay_script = |s: &str| replay("script", s);
    let replay_image = |s: &str| replay("image", s);
    let mut tree_ctx = ctx.clone();
    if script.is_some() {
        tree_ctx.environment.supported_script = Some(&replay_script);
    }
    if image.is_some() {
        tree_ctx.environment.image_lookup = Some(&replay_image);
    }
    let orig = expression.eval_tree_reference(&tree_ctx);
    assert!(observed.lock().unwrap().is_empty(), "extra VM host query");
    Some((v, orig))
}

#[cfg(test)]
mod checks;

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Reader, Result, Wire, Writer};
    impl Wire for Program {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.inputs)?;
            w.put(&self.kind)?;
            w.put(&self.ramp)?;
            self.function.save(w)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let inputs = r.get()?;
            let kind = r.get()?;
            let ramp = r.get()?;
            let function = Function::restore(r, &inputs, 0)?;
            Ok(Self { inputs, kind, ramp, function })
        }
    }
}
