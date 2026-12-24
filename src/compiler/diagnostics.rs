//! Reproduce compiler decisions on demand without warming an expression's interval cache.
use super::*;

/// Why compilation selected the expression tree before evaluating any features.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fallback {
    /// The test configuration disabled compilation.
    Disabled,
    /// The expression can be evaluated once per layer without feature inputs.
    CameraOnly,
    /// The input frame ran out of slots for fields and context values.
    InputLimit,
    /// Lowering visited more expression nodes than the compiler allows.
    NodeLimit,
    /// The lowered program exceeded the operation budget.
    OperationLimit,
    /// Bytecode emission needed more temporary slots than the VM provides.
    TemporaryLimit,
    /// Bytecode emission failed without a more specific recorded cause.
    Emission,
    /// The label evaluator cannot handle this formatted expression.
    UnsupportedLabel,
    /// The compiler cannot represent the expression's result type.
    UnsupportedResult,
    /// The named operation could not be lowered with these operands.
    Unsupported(&'static str),
}

/// Execution paths before and after preparing an expression for a zoom level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Inspection {
    /// The backend chosen when the expression was compiled.
    pub original: Backend,
    /// The reason for tree evaluation, present only when `original` is `Backend::Ast`.
    pub original_fallback: Option<Fallback>,
    /// The backend a scan will attempt before any feature-dependent checks.
    pub at_zoom: Backend,
    /// The reason for tree evaluation, present only when `at_zoom` is `Backend::Ast`.
    pub zoom_fallback: Option<Fallback>,
}

thread_local! {
    static REASON: Cell<Option<Fallback>> = const { Cell::new(None) };
}

// The innermost failure describes the operation that stopped lowering.
pub(super) fn reject(reason: Fallback) {
    if REASON.get().is_none() {
        REASON.set(Some(reason));
    }
}

pub(super) fn unsupported(e: &Expr) -> Fallback {
    use Node::*;
    Fallback::Unsupported(match &e.node {
        Literal(_) => "literal",
        Compound { name, .. } => name,
        Assertion { .. } => e.ty.kind(),
        Coercion { .. } => match e.ty {
            Type::Number => "to-number",
            Type::Boolean => "to-boolean",
            Type::Color => "to-color",
            Type::String => "to-string",
            _ => "coercion",
        },
        Let { .. } => "let",
        Var { .. } => "var",
        At { .. } => "at",
        In { .. } => "in",
        IndexOf { .. } => "index-of",
        Slice { .. } => "slice",
        Length { .. } => "length",
        Case { .. } => "case",
        Match { .. } => "match",
        Coalesce(_) => "coalesce",
        Step { .. } => "step",
        Interpolate(_) => "interpolate",
        Comparison { op, .. } => op.name(),
        Collator { .. } | FixedCollator(_) => "collator",
        Format(_) => "format",
        NumberFormat { .. } => "number-format",
        Image(_) => "image",
        GlobalState(_) => "global-state",
        Within { .. } => "within",
        Distance { .. } => "distance",
        Semiliteral(_) => "array",
    })
}

fn reason(e: &Expr) -> Fallback {
    if mode() == 0 {
        return Fallback::Disabled;
    }
    REASON.take().unwrap_or_else(|| match e.ty {
        Type::Formatted => Fallback::UnsupportedLabel,
        Type::Number
        | Type::Boolean
        | Type::Color
        | Type::String
        | Type::Array(..)
        | Type::NumberArray
        | Type::ResolvedImage => unsupported(e),
        _ => Fallback::UnsupportedResult,
    })
}

/// Inspect with the same compiler switches used to construct the expression.
/// No feature is evaluated. A failed specialization can reuse the original program.
pub fn inspect(e: &crate::Expression, zoom: f64) -> Inspection {
    let counts = COUNTS.get();
    let previous = REASON.take();
    let original = backend(e);
    let original_fallback = (original == Backend::Ast).then(|| {
        let _ = Program::build(&e.expr, e.global_state.as_ref());
        reason(&e.expr)
    });
    let mut at_zoom = original;
    let mut zoom_fallback = original_fallback;
    if zoom.is_finite() && e.kind == crate::Kind::Composite {
        REASON.set(None);
        if let Some(program) = zoom::ZoomPrograms::default().prepare(e, zoom).0 {
            at_zoom = match &program.function.code {
                Code::Bytecode(vm) => Backend::Vm { instructions: vm.instruction_count() },
                Code::Tree(..) => Backend::Ir,
            };
        }
        zoom_fallback = (at_zoom == Backend::Ast).then(|| reason(&e.expr));
    }
    REASON.set(previous);
    COUNTS.set(counts);
    Inspection { original, original_fallback, at_zoom, zoom_fallback }
}
