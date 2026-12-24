//! Zoom specialization and worker-local expression evaluation.
use super::*;

/// An expression specialized for one zoom, for repeated use across features.
#[derive(Clone)]
pub(crate) struct PreparedExpression<'a> {
    expression: &'a Expression,
    zoom: f64,
    zoom_input: f64,
    pub(crate) palette: Option<Arc<[Arc<color::Color>]>>,
    pub(crate) program: Option<Arc<compiler::Program>>,
}

impl PreparedExpression<'_> {
    #[cfg(feature = "internal-testing")]
    pub(crate) fn paint_sample(
        &self,
        ctx: &EvalContext,
        local: &mut PreparedBindings,
    ) -> Option<compiler::PaintSample> {
        #[cfg(not(feature = "internal-verify-vm"))]
        {
            self.paint_sample_raw(ctx, local)
        }
        #[cfg(feature = "internal-verify-vm")]
        {
            let (result, tree) =
                compiler::with_reference(self.expression, ctx, |vm_ctx| self.paint_sample_raw(vm_ctx, local))?;
            match result {
                compiler::PaintSample::Number(n) => assert_eq!(tree.as_f64().map(f64::to_bits), Some(n.to_bits())),
                compiler::PaintSample::Color(c) => {
                    assert_eq!(tree.as_color().unwrap().premultiplied_rgba().map(f64::to_bits), c.map(f64::to_bits));
                }
            }
            Some(result)
        }
    }

    #[cfg(feature = "internal-testing")]
    fn paint_sample_raw(&self, ctx: &EvalContext, local: &mut PreparedBindings) -> Option<compiler::PaintSample> {
        let zoom = ctx.environment.globals.zoom;
        let defaults = self.expression.dynamic_defaults.as_deref();
        if zoom.to_bits() == self.zoom.to_bits()
            && let Some(program) = &self.program
        {
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|p| p.specialized_scalar += 1);
            program.eval_paint(ctx, self.zoom_input, self.palette.as_deref(), &mut local.specialized, defaults)
        } else {
            self.expression.compiled.as_ref()?.eval_paint(ctx, zoom, None, &mut local.original, defaults)
        }
    }

    #[cfg(test)]
    /// Evaluate with the supplied context, preserving runtime errors. Other
    /// zooms and unsupported expressions use the original program.
    pub fn try_evaluate(&self, ctx: &EvalContext) -> Result<Value, RuntimeError> {
        self.expression.check_enum(self.evaluate_local(ctx, None, None))
    }

    pub(crate) fn evaluate_local(
        &self,
        ctx: &EvalContext,
        local: Option<&mut PreparedBindings>,
        spare: Option<&mut Option<Arc<color::Color>>>,
    ) -> Result<Value, RuntimeError> {
        let same_zoom = ctx.environment.globals.zoom.to_bits() == self.zoom.to_bits();
        let result = if same_zoom && let Some(p) = &self.program {
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|p| p.specialized_scalar += 1);
            let palette = match (self.palette.as_deref(), spare) {
                (Some(colors), _) => compiler::Palette::Prepared(colors),
                (None, Some(slot)) => compiler::Palette::Reuse(slot),
                (None, None) => compiler::Palette::Direct,
            };
            compiler::dispatch_with(
                self.expression,
                ctx,
                self.zoom_input,
                Some(p),
                palette,
                local.map(|b| &mut b.specialized),
            )
        } else {
            if let Some(label) = &self.expression.label {
                return compiler::dispatch_label(self.expression, label, ctx)
                    .unwrap_or_else(|| self.expression.eval_tree(ctx));
            }
            let palette = spare.map_or(compiler::Palette::Direct, compiler::Palette::Reuse);
            compiler::dispatch_local(self.expression, ctx, local.map(|b| &mut b.original), palette)
        };
        result.map_or_else(|| self.expression.eval_tree(ctx), Ok)
    }

    /// Apply the same defaults as [`Expression::evaluate`].
    #[cfg(test)]
    pub fn evaluate(&self, ctx: &EvalContext) -> Value {
        self.evaluate_with_defaults(ctx, None, None)
    }

    pub(crate) fn evaluate_with_defaults(
        &self,
        ctx: &EvalContext,
        local: Option<&mut PreparedBindings>,
        spare: Option<&mut Option<Arc<color::Color>>>,
    ) -> Value {
        self.expression.with_default(self.evaluate_local(ctx, local, spare))
    }
}

// Specialization can change both slot numbers and string IDs for the same tile.
#[derive(Default)]
pub(crate) struct PreparedBindings {
    pub(crate) specialized: compiler::tile_inputs::BoundDictionary,
    pub(crate) original: compiler::tile_inputs::BoundDictionary,
}

/// Worker-local evaluation of an expression or property across features.
/// Composite expressions specialize lazily for the current zoom.
pub struct ExpressionScan<'a> {
    target: ScanTarget<'a>,
    pub(crate) bindings: PreparedBindings,
    colors: compiler::ScanColors,
}

enum ScanTarget<'a> {
    Expression(&'a Expression, Option<PreparedExpression<'a>>),
    Direct(&'a PropertyValue),
    Sections(&'a Expression, Value),
}

impl<'a> ExpressionScan<'a> {
    fn new(target: ScanTarget<'a>) -> Self {
        Self { target, bindings: Default::default(), colors: Default::default() }
    }

    fn spatial_expression(&self) -> Option<&Expression> {
        match self.target {
            ScanTarget::Expression(expr, _) | ScanTarget::Sections(expr, _) if expr.needs_geometry() => Some(expr),
            _ => None,
        }
    }

    /// Evaluate a single row using a borrowed spatial host, with property defaults.
    pub fn evaluate_spatial(&mut self, ctx: &EvalContext, row: &crate::spatial::SpatialRow) -> Value {
        match self.spatial_expression() {
            Some(expr) => expr.evaluate_spatial(ctx, row),
            None => self.evaluate(ctx),
        }
    }

    /// Evaluate a single spatial row without applying property defaults.
    pub fn try_evaluate_spatial(
        &mut self,
        ctx: &EvalContext,
        row: &crate::spatial::SpatialRow,
    ) -> Result<Value, RuntimeError> {
        match self.spatial_expression() {
            Some(expr) => expr.try_evaluate_spatial(ctx, row),
            None => self.try_evaluate(ctx),
        }
    }

    /// Return the raw value or runtime error for this context.
    pub fn try_evaluate(&mut self, ctx: &EvalContext) -> Result<Value, RuntimeError> {
        let result = self.evaluate_raw(ctx);
        match self.target {
            ScanTarget::Expression(expr, _) | ScanTarget::Sections(expr, _) => expr.check_enum(result),
            ScanTarget::Direct(_) => result,
        }
    }

    fn evaluate_raw(&mut self, ctx: &EvalContext) -> expr::EvalResult {
        match &mut self.target {
            ScanTarget::Direct(value) => value.try_evaluate(ctx),
            ScanTarget::Sections(expr, previous) => {
                if compiler::refill_label(expr, ctx, previous) {
                    return Ok(previous.clone());
                }
                *previous = Value::Null;
                let value = if let Some(label) = &expr.label {
                    compiler::dispatch_label(expr, label, ctx).unwrap_or_else(|| expr.eval_tree(ctx))?
                } else {
                    match compiler::dispatch(expr, ctx) {
                        Some(v) => v,
                        None => expr.eval_tree(ctx)?,
                    }
                };
                *previous = value.clone();
                Ok(value)
            }
            ScanTarget::Expression(expr, current) => {
                if expr.kind == Kind::Composite {
                    let zoom = ctx.globals().zoom;
                    if current.as_ref().is_none_or(|p| p.zoom.to_bits() != zoom.to_bits()) {
                        // Two zoom intervals can assign different slots to the same dictionary.
                        self.bindings.specialized = Default::default();
                        *current = Some(expr.prepare_zoom(zoom));
                    }
                    if let Some(p) = current
                        && p.program.is_some()
                    {
                        return p.evaluate_local(ctx, Some(&mut self.bindings), None);
                    }
                }
                expr.try_evaluate_scanned(
                    ctx,
                    Some(&mut self.bindings.original),
                    compiler::Palette::Scan(&mut self.colors),
                )
            }
        }
    }

    /// Apply the same defaults as the original expression or property.
    pub fn evaluate(&mut self, ctx: &EvalContext) -> Value {
        match self.target {
            ScanTarget::Direct(value) => value.evaluate(ctx),
            ScanTarget::Expression(expr, _) | ScanTarget::Sections(expr, _) => {
                expr.with_default(self.evaluate_raw(ctx))
            }
        }
    }
}

impl PropertyValue {
    /// Scan a property with the same defaults and errors as individual evaluation.
    pub fn scan(&self) -> ExpressionScan<'_> {
        match self.as_expression() {
            Some(e) => e.scan(),
            None => ExpressionScan::new(ScanTarget::Direct(self)),
        }
    }
}

impl Expression {
    /// Create one scan per worker. Reuse it as features, tiles and zooms change.
    pub fn scan(&self) -> ExpressionScan<'_> {
        if matches!(self.label.as_deref(), Some(compiler::label::Label::Sections(_))) {
            return ExpressionScan::new(ScanTarget::Sections(self, Value::Null));
        }
        ExpressionScan::new(ScanTarget::Expression(self, None))
    }

    pub(crate) fn evaluate_local(
        &self,
        ctx: &EvalContext,
        local: Option<&mut compiler::tile_inputs::BoundDictionary>,
    ) -> Value {
        self.with_default(self.try_evaluate_scanned(ctx, local, compiler::Palette::Direct))
    }

    fn try_evaluate_scanned(
        &self,
        ctx: &EvalContext,
        local: Option<&mut compiler::tile_inputs::BoundDictionary>,
        palette: compiler::Palette<'_>,
    ) -> Result<Value, RuntimeError> {
        if let Some(label) = &self.label {
            return compiler::dispatch_label(self, label, ctx).unwrap_or_else(|| self.eval_tree(ctx));
        }
        compiler::dispatch_local(self, ctx, local, palette).map_or_else(|| self.eval_tree(ctx), Ok)
    }

    pub(crate) fn prepare_zoom(&self, zoom: f64) -> PreparedExpression<'_> {
        let (program, zoom_input) = if zoom.is_finite() && self.kind == Kind::Composite {
            self.zoom_programs.prepare(self, zoom)
        } else {
            (None, zoom)
        };
        let palette = program.as_ref().and_then(|p| p.palette(zoom));
        PreparedExpression { expression: self, zoom, zoom_input, program, palette }
    }
}
