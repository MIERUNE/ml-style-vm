//! Typed numeric and color outputs for caller-selected features.
use super::{Environment, EvalContext, Feature, MAX_ROWS, Memo, Output, PropertyPlan, PropertyRows, RowCache, Value};
use crate::compiler::PaintSample;
use crate::{ColorRamp, Object, Properties, classification::Input};
use alloc::sync::Arc;

/// How the benchmark obtains each scalar before writing its destination column.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaintMode {
    /// Use the same Value results as a property scan.
    #[cfg(feature = "internal-testing")]
    Values,
    /// Write unshared VM numbers and colors without constructing a Value.
    Direct,
}

/// Errors when preparing or filling typed paint columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum PaintError {
    /// The scan needs a finite zoom and one or two endpoints.
    InvalidEndpoints,
    /// The number of columns or the length of a column differs from the selection.
    ShapeMismatch,
    /// An effective property value does not match its destination column.
    TypeMismatch,
    /// This selection requires spatial inputs.
    MissingEvaluator,
}

impl core::fmt::Display for PaintError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::InvalidEndpoints => "expected one or two endpoints and a finite zoom",
            Self::ShapeMismatch => "paint column dimensions do not match the selected outputs and features",
            Self::TypeMismatch => "expected numeric or color paint matching the output column",
            Self::MissingEvaluator => "spatial paint needs a spatial row",
        })
    }
}

impl core::error::Error for PaintError {}

/// Component precision of caller-owned paint buffers.
pub trait PaintComponent: Copy {
    /// Convert a component at the destination precision.
    fn from_paint(value: f64) -> Self;
}

impl PaintComponent for f32 {
    fn from_paint(value: f64) -> Self {
        value as f32
    }
}

impl PaintComponent for f64 {
    fn from_paint(value: f64) -> Self {
        value
    }
}

/// One caller-owned column. Each row holds either z or the pair (z, z + 1).
/// Keep f64 if the consumer applies opacity or computes geometry before rounding.
#[non_exhaustive]
pub enum PaintColumn<'a, const N: usize, T = f32> {
    /// One numeric paint value per zoom endpoint, in selection order.
    Number(&'a mut [[T; N]]),
    /// Premultiplied sRGB channels followed by alpha.
    Color(&'a mut [[[T; 4]; N]]),
}

impl<const N: usize, T: PaintComponent> PaintColumn<'_, N, T> {
    fn len(&self) -> usize {
        match self {
            Self::Number(rows) => rows.len(),
            Self::Color(rows) => rows.len(),
        }
    }

    fn write(&mut self, row: usize, end: usize, value: &Value) -> Result<(), PaintError> {
        match self {
            Self::Number(rows) => rows[row][end] = T::from_paint(value.as_f64().ok_or(PaintError::TypeMismatch)?),
            Self::Color(rows) => {
                rows[row][end] =
                    value.as_color().ok_or(PaintError::TypeMismatch)?.premultiplied_rgba().map(T::from_paint);
            }
        }
        Ok(())
    }

    fn fill_constant(&mut self, value: &Value) -> Result<(), PaintError> {
        match self {
            Self::Number(rows) => {
                let n = value.as_f64().ok_or(PaintError::TypeMismatch)?;
                rows.fill([T::from_paint(n); N]);
            }
            Self::Color(rows) => {
                let c = value.as_color().ok_or(PaintError::TypeMismatch)?;
                rows.fill([c.premultiplied_rgba().map(T::from_paint); N]);
            }
        }
        Ok(())
    }

    fn reuse(&mut self, row: usize, previous: usize) {
        match self {
            Self::Number(rows) => rows[row] = rows[previous],
            Self::Color(rows) => rows[row] = rows[previous],
        }
    }
}

#[cfg(feature = "internal-testing")]
/// Write one or two endpoints for the same selected feature indices, in selection order.
/// Choose N=1 for source paint and N=2 for composite paint. The caller supplies
/// non-null numeric or color properties and an output column per property.
/// The matcher has already selected features at the tile zoom. This uses [`PaintMode::Direct`].
pub fn write_paint_columns<'a, const N: usize>(
    plan: &PropertyPlan,
    env: &Environment<'_>,
    features: &[Feature],
    indices: &[usize],
    mut state: impl FnMut(usize) -> Option<&'a Object>,
    columns: &mut [PaintColumn<'_, N>],
) {
    let rows = indices.iter().map(|&id| (&features[id], state(id)));
    write_paint_rows(plan, env, rows, PaintMode::Direct, columns);
}

#[cfg(feature = "internal-testing")]
/// Evaluate already selected features held in a renderer bucket. Each row
/// borrows the feature and any state, and spatial inputs are absent.
/// As in [`write_paint_columns`], the output buffers must match the plan and row count.
pub fn write_paint_rows<'a, const N: usize, T: PaintComponent>(
    plan: &PropertyPlan,
    env: &Environment<'_>,
    rows: impl ExactSizeIterator<Item = (&'a Feature, Option<&'a Object>)>,
    mode: PaintMode,
    columns: &mut [PaintColumn<'_, N, T>],
) {
    BenchPaintScan::new(plan, env).write(rows, mode, columns);
}

/// Benchmark adapter for comparing direct and value-based output.
#[cfg(feature = "internal-testing")]
pub struct BenchPaintScan<'a, const N: usize>(PaintScan<'a, N>);

#[cfg(feature = "internal-testing")]
impl<'a, const N: usize> BenchPaintScan<'a, N> {
    /// Prepare one or two endpoints for benchmark runs.
    pub fn new(plan: &'a PropertyPlan, env: &'a Environment<'a>) -> Self {
        Self(PaintScan::new(plan, env).unwrap())
    }

    /// Fill the columns using the selected evaluation mode.
    pub fn write<'f, T: PaintComponent>(
        &mut self,
        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>)>,
        mode: PaintMode,
        columns: &mut [PaintColumn<'_, N, T>],
    ) {
        self.write_spatial(rows.map(|(f, s)| (f, s, None)), mode, columns);
    }

    /// Fill the columns with optional per-row spatial inputs.
    pub fn write_spatial<'f, T: PaintComponent>(
        &mut self,
        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>, Option<crate::spatial::SpatialRow<'f>>)>,
        mode: PaintMode,
        columns: &mut [PaintColumn<'_, N, T>],
    ) {
        self.0.write_rows(rows, mode, columns).unwrap();
    }
}

/// Prepared paint programs for multiple buckets at one display zoom.
///
/// N is 1 for source paint or 2 for a composite pair at z and z + 1.
/// The scan borrows the plan and environment. Each write borrows its own
/// features, state, and destination buffers only for the duration of the call.
pub struct PaintScan<'a, const N: usize> {
    env: &'a Environment<'a>,
    endpoints: [PropertyRows<'a>; N],
    cache: RowCache,
}

impl<'a, const N: usize> PaintScan<'a, N> {
    /// Prepare the endpoints once for the supplied plan and environment.
    pub fn new(plan: &'a PropertyPlan, env: &'a Environment<'a>) -> Result<Self, PaintError> {
        let z = env.globals.zoom;
        if !matches!(N, 1 | 2) || !z.is_finite() {
            return Err(PaintError::InvalidEndpoints);
        }
        let endpoints = core::array::from_fn(|i| plan.scan_with_width(z + i as f64, 0));
        Ok(Self { env, endpoints, cache: RowCache::default() })
    }

    /// Write one column per plan output, in plan order, with one row per feature.
    /// Each feature carries its state or explicit absence of state. Dimensions
    /// and spatial dependencies are checked before writing. Discard the output
    /// on a type mismatch, which can occur after some rows have been written.
    pub fn write<'f, T: PaintComponent>(
        &mut self,
        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>)>,
        columns: &mut [PaintColumn<'_, N, T>],
    ) -> Result<(), PaintError> {
        if self.endpoints[0].plan.dependencies().contains(crate::Dependencies::GEOMETRY) {
            return Err(PaintError::MissingEvaluator);
        }
        self.write_rows(rows.map(|(f, s)| (f, s, None)), PaintMode::Direct, columns)
    }

    /// Like [Self::write], with a caller-supplied spatial evaluator and row
    /// for every selected feature.
    pub fn write_spatial<'f, T: PaintComponent>(
        &mut self,
        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>, crate::spatial::SpatialRow<'f>)>,
        columns: &mut [PaintColumn<'_, N, T>],
    ) -> Result<(), PaintError> {
        self.write_rows(rows.map(|(f, s, r)| (f, s, Some(r))), PaintMode::Direct, columns)
    }

    fn write_rows<'f, T: PaintComponent>(
        &mut self,
        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>, Option<crate::spatial::SpatialRow<'f>>)>,
        mode: PaintMode,
        columns: &mut [PaintColumn<'_, N, T>],
    ) -> Result<(), PaintError> {
        let plan = self.endpoints[0].plan;
        if columns.len() != plan.output_count() || columns.iter().any(|c| c.len() != rows.len()) {
            return Err(PaintError::ShapeMismatch);
        }
        if rows.len() == 0 || columns.is_empty() {
            return Ok(());
        }
        // Pull the first row once so the general loop pays no per-row cost
        // for peeking at the input representation.
        let mut rows = rows.enumerate();
        let mut current = rows.next();
        if mode == PaintMode::Direct
            && let Some(direct) = DirectRamp::new(plan)
            && let Some((_, (first, _, _))) = &current
            // Keep dictionary caching for property reads on tag batches.
            // Both paths support mixed rows.
            && (matches!(direct.input, Input::Id) || !matches!(first.properties, Properties::Tags(_)))
        {
            for (column, output) in columns.iter_mut().zip(&plan.outputs) {
                if let Output::Direct(i) = *output {
                    column.fill_constant(plan.direct[i].as_literal().unwrap())?;
                }
            }
            let PaintColumn::Color(colors) = &mut columns[direct.slot] else { return Err(PaintError::TypeMismatch) };
            let mut interval = 0;
            while let Some((row, (feature, _, _))) = current {
                colors[row] = [direct.sample(feature, &mut interval).map(T::from_paint); N];
                current = rows.next();
            }
            return Ok(());
        }
        let z = self.env.globals.zoom;
        let mut ctx = self.env.context();

        let endpoints = &mut self.endpoints;
        let cache = &mut self.cache;
        // Offsets refer to the current caller's buffers, even when two writes
        // happen to share the same tag table. Keep only the allocated storage.
        cache.clear();
        while let Some((row, (feature, state, spatial))) = current {
            ctx.set_feature(feature);
            ctx.set_feature_state(state);

            // Property slots are plan-wide. The prepared bytecode bindings and
            // cached results are zoom-specific, so keep those separate.
            let (first, others) = endpoints.split_first_mut().unwrap();
            let previous = first.table.as_ptr();
            let bound = first.bind(Some(&feature.properties));
            let changed = previous != first.table.as_ptr();
            // The output buffers already own the complete pair. Index earlier
            // rows with the same eligibility and bounded keys as PropertyScan.
            if bound
                && plan.reuse_rows
                && let Some(key) = cache.key(changed, &first.tags)
            {
                if let Some(&source) = cache.offsets.get(&key) {
                    cache.reused = true;
                    for column in &mut *columns {
                        column.reuse(row, source);
                    }
                    current = rows.next();
                    continue;
                }
                if cache.offsets.len() < MAX_ROWS {
                    cache.offsets.insert(key, row);
                }
            }
            for other in others {
                for i in other.touched.drain(..) {
                    other.shared[i] = None;
                }
                if bound {
                    if changed {
                        for program in &mut other.states {
                            program.dictionary.clear();
                        }
                    }
                    other.tags.copy_from_slice(&first.tags);
                }
            }
            for (end, rows) in endpoints.iter_mut().enumerate() {
                ctx.set_zoom(z + end as f64);
                rows.write_columns((&ctx, spatial.as_ref()), bound, row, end, mode, columns)?;
            }
            current = rows.next();
        }
        Ok(())
    }
}

// A single fixed ramp can consume the input column directly. Literal
// companions (such as opacity) need only one conversion per write.
struct DirectRamp<'a> {
    slot: usize,
    input: Input,
    ramp: ColorRamp<'a>,
    fallback: [f64; 4],
}

impl<'a> DirectRamp<'a> {
    fn new(plan: &'a PropertyPlan) -> Option<Self> {
        let [program] = plan.programs.as_slice() else { return None };
        if program.shared.is_some() || plan.direct.iter().any(|p| p.as_literal().is_none()) {
            return None;
        }
        let expr = &program.expr;
        let crate::expr::Node::Interpolate(node) = &expr.expr.node else { return None };
        if node.labels.len() < 2 {
            return None;
        }
        Some(Self {
            slot: plan.outputs.iter().position(|o| matches!(o, Output::Expression(_)))?,
            input: Input::numeric(&node.input)?,
            ramp: node.color_ramp()?,
            fallback: expr.default.as_color()?.premultiplied_rgba(),
        })
    }
    fn sample(&self, feature: &Feature, interval: &mut usize) -> [f64; 4] {
        self.input
            .read(feature)
            .as_f64()
            .filter(|v| !v.is_nan())
            .and_then(|v| self.ramp.sample(v, interval).ok())
            .map_or(self.fallback, |c| c.premultiplied_rgba())
    }
}

impl PropertyRows<'_> {
    // Consume each result immediately, without staging a row of Values.
    fn write_columns<const N: usize, T: PaintComponent>(
        &mut self,
        input: (&EvalContext<'_>, Option<&crate::spatial::SpatialRow>),
        bound: bool,
        row: usize,
        end: usize,
        mode: PaintMode,
        columns: &mut [PaintColumn<'_, N, T>],
    ) -> Result<(), PaintError> {
        let (ctx, host) = input;
        for (column, &output) in columns.iter_mut().zip(&self.plan.outputs) {
            let i = match output {
                Output::Direct(i) => {
                    let property = &self.plan.direct[i];
                    let evaluated;
                    let value = match property.as_literal() {
                        Some(value) => value,
                        None => {
                            evaluated = property.evaluate(ctx);
                            &evaluated
                        }
                    };
                    column.write(row, end, value)?;
                    continue;
                }
                Output::Expression(i) => i,
            };
            let program = &self.plan.programs[i];
            if let Some(slot) = program.shared
                && let Some(value) = &self.shared[slot]
            {
                column.write(row, end, value)?;
                continue;
            }
            if let Some(host) = host
                && program.expr.needs_geometry()
            {
                let value = program.expr.evaluate_spatial(ctx, host);
                column.write(row, end, &value)?;
                if let Some(slot) = program.shared {
                    self.touched.push(slot);
                    self.shared[slot] = Some(value);
                }
                continue;
            }
            let state = &mut self.states[i];
            // Shared outputs and memoized programs still need their cache entry.
            let cached = match program.memo {
                Memo::None => false,
                Memo::Tag(_) => bound,
                Memo::Camera => true,
            };
            if mode == PaintMode::Direct && program.shared.is_none() && !cached {
                match self.programs[i].paint_sample(ctx, &mut state.bindings) {
                    Some(PaintSample::Number(n)) => {
                        let PaintColumn::Number(v) = column else { return Err(PaintError::TypeMismatch) };
                        v[row][end] = T::from_paint(n);
                    }
                    Some(PaintSample::Color(c)) => {
                        let PaintColumn::Color(v) = column else { return Err(PaintError::TypeMismatch) };
                        v[row][end] = c.map(T::from_paint);
                    }
                    None => {
                        // An unsupported expression or a failed VM guard takes
                        // the usual tree/default path without retrying the VM.
                        let value = program.expr.with_default(program.expr.eval_tree(ctx));
                        column.write(row, end, &value)?;
                    }
                }
                continue;
            }
            let value = program.value(&self.programs[i], state, ctx, bound, &self.tags);
            column.write(row, end, &value)?;
            if let Some(slot) = program.shared {
                self.touched.push(slot);
                self.shared[slot] = Some(value);
            } else if state.color.is_none()
                && let Value::Color(mut color) = value
                && Arc::get_mut(&mut color).is_some()
            {
                state.color = Some(color);
            }
        }
        Ok(())
    }
}
