//! Experiment for matched paint rows. Only built with internal-testing.
use super::{Environment, EvalContext, Feature, MAX_ROWS, Memo, Output, PropertyPlan, PropertyRows, RowCache, Value};
use crate::Object;
use crate::compiler::PaintSample;
use alloc::sync::Arc;

/// How the benchmark obtains each scalar before writing its destination column.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PaintMode {
    /// Use the same Value results as a property scan.
    Values,
    /// Write unshared VM numbers and colors without constructing a Value.
    Direct,
}

/// Component precision of caller-owned paint buffers.
pub trait PaintComponent: Copy {
    /// Convert at the consumer's precision boundary.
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

    fn write(&mut self, row: usize, end: usize, value: &Value) {
        match self {
            Self::Number(rows) => rows[row][end] = T::from_paint(value.as_f64().expect("numeric paint")),
            Self::Color(rows) => {
                rows[row][end] = value.as_color().expect("color paint").premultiplied_rgba().map(T::from_paint);
            }
        }
    }

    fn reuse(&mut self, row: usize, previous: usize) {
        match self {
            Self::Number(rows) => rows[row] = rows[previous],
            Self::Color(rows) => rows[row] = rows[previous],
        }
    }
}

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
    if rows.len() == 0 || columns.is_empty() {
        assert!(matches!(N, 1 | 2) && env.globals.zoom.is_finite());
        validate(plan, rows.len(), columns);
        return;
    }
    PaintScan::new(plan, env).write(rows, mode, columns);
}

fn validate<const N: usize, T: PaintComponent>(plan: &PropertyPlan, len: usize, columns: &[PaintColumn<'_, N, T>]) {
    assert_eq!(columns.len(), plan.output_count());
    assert!(columns.iter().all(|column| column.len() == len));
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
    pub fn new(plan: &'a PropertyPlan, env: &'a Environment<'a>) -> Self {
        let z = env.globals.zoom;
        assert!(matches!(N, 1 | 2) && z.is_finite());
        let endpoints = core::array::from_fn(|i| plan.scan_with_width(z + i as f64, 0));
        Self { env, endpoints, cache: RowCache::default() }
    }

    /// Write a bucket in selection order without a spatial provider.
    /// Every output column must have as many rows as the iterator.
    pub fn write<'f, T: PaintComponent>(
        &mut self,

        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>)>,
        mode: PaintMode,
        columns: &mut [PaintColumn<'_, N, T>],
    ) {
        self.write_spatial(rows.map(|(f, s)| (f, s, None)), mode, columns);
    }

    /// Keep the caller's spatial row paired with each selected feature.
    pub fn write_spatial<'f, T: PaintComponent>(
        &mut self,
        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>, Option<crate::spatial::SpatialRow<'f>>)>,
        mode: PaintMode,
        columns: &mut [PaintColumn<'_, N, T>],
    ) {
        let plan = self.endpoints[0].plan;
        validate(plan, rows.len(), columns);
        if rows.len() == 0 || columns.is_empty() {
            return;
        }
        let z = self.env.globals.zoom;
        let mut ctx = self.env.context();

        let endpoints = &mut self.endpoints;
        let cache = &mut self.cache;
        // Offsets refer to the current caller's buffers, even when two writes
        // happen to share the same tag table. Keep only the allocated storage.
        cache.clear();
        for (row, (feature, state, spatial)) in rows.enumerate() {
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
                rows.write_columns((&ctx, spatial.as_ref()), bound, row, end, mode, columns);
            }
        }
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
    ) {
        let (ctx, host) = input;
        for (column, &output) in columns.iter_mut().zip(&self.plan.outputs) {
            let i = match output {
                Output::Direct(i) => {
                    column.write(row, end, &self.plan.direct[i].evaluate(ctx));
                    continue;
                }
                Output::Expression(i) => i,
            };
            let program = &self.plan.programs[i];
            if let Some(slot) = program.shared
                && let Some(value) = &self.shared[slot]
            {
                column.write(row, end, value);
                continue;
            }
            if let Some(host) = host
                && program.expr.needs_geometry()
            {
                let value = program.expr.evaluate_spatial(ctx, host);
                column.write(row, end, &value);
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
                        let PaintColumn::Number(v) = column else { panic!("color paint") };
                        v[row][end] = T::from_paint(n);
                    }
                    Some(PaintSample::Color(c)) => {
                        let PaintColumn::Color(v) = column else { panic!("numeric paint") };
                        v[row][end] = c.map(T::from_paint);
                    }
                    None => {
                        // An unsupported expression or a failed VM guard takes
                        // the usual tree/default path without retrying the VM.
                        let value = program.expr.with_default(program.expr.eval_tree(ctx));
                        column.write(row, end, &value);
                    }
                }
                continue;
            }
            let value = program.value(&self.programs[i], state, ctx, bound, &self.tags);
            column.write(row, end, &value);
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
    }
}
