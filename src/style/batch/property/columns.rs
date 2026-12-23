//! Typed output for selected paint rows.
use super::{Environment, EvalContext, Feature, MAX_ROWS, Memo, Output, PropertyPlan, PropertyRows, RowCache, Value};
use crate::compiler::PaintSample;
use crate::{CanonicalTileId, Object};
use alloc::sync::Arc;

/// Storage required by one output of a numeric or color property plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PaintType {
    /// One scalar per endpoint.
    Number,
    /// Four premultiplied RGBA channels per endpoint.
    Color,
}

/// Invalid paint plan, destination or evaluated value. Indices start at zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PaintError {
    /// A scan must have one or two endpoints.
    EndpointCount,
    /// The starting zoom must be finite.
    InvalidZoom,
    /// The output has no known numeric or color type.
    UnsupportedOutput(usize),
    /// Supply exactly one column per plan output.
    ColumnCount,
    /// This column does not match the plan's output type.
    ColumnType(usize),
    /// This column's length differs from the input row count.
    ColumnLength(usize),
    /// The iterator yielded a different number of rows than advertised.
    RowCount,
    /// An evaluated value or its fallback cannot be stored in the column.
    InvalidValue {
        /// Index in the input iterator.
        row: usize,
        /// Index in the property plan.
        column: usize,
    },
}

impl core::fmt::Display for PaintError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::EndpointCount => f.write_str("expected one or two paint endpoints"),
            Self::InvalidZoom => f.write_str("paint zoom must be finite"),
            Self::UnsupportedOutput(i) => write!(f, "output {i} requires a number or color"),
            Self::ColumnCount => f.write_str("expected one paint column per output"),
            Self::ColumnType(i) => write!(f, "incorrect type for paint column {i}"),
            Self::ColumnLength(i) => write!(f, "incorrect length for paint column {i}"),
            Self::RowCount => f.write_str("input iterator length changed during evaluation"),
            Self::InvalidValue { row, column } => write!(f, "invalid paint value at row {row}, column {column}"),
        }
    }
}

impl core::error::Error for PaintError {}

impl PropertyPlan {
    /// Required column type at an output index, or None for other types and
    /// out-of-range indices. This inspects the declaration without evaluation.
    pub fn paint_type(&self, index: usize) -> Option<PaintType> {
        use crate::property::PropertyRepr;
        match *self.outputs.get(index)? {
            Output::Expression(i) => match self.programs[i].expr.expr.ty {
                crate::Type::Number => Some(PaintType::Number),
                crate::Type::Color => Some(PaintType::Color),
                _ => None,
            },
            Output::Direct(i) => match &self.direct[i].0 {
                PropertyRepr::Constant(Value::Number(_)) => Some(PaintType::Number),
                PropertyRepr::Constant(Value::Color(_)) => Some(PaintType::Color),
                PropertyRepr::Function(func) => match func.output_type() {
                    "number" => Some(PaintType::Number),
                    "color" => Some(PaintType::Color),
                    _ => None,
                },
                _ => None,
            },
        }
    }
}

mod sealed {
    #[expect(unnameable_types, reason = "Seal PaintComponent to the two supported floating-point formats.")]
    pub trait Component {}
    impl Component for f32 {}
    impl Component for f64 {}
}

/// Component precision of caller-owned paint buffers. Only `f32` and `f64` implement this trait.
pub trait PaintComponent: Copy + sealed::Component {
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

    fn write(&mut self, row: usize, end: usize, value: &Value) -> Option<()> {
        match self {
            Self::Number(rows) => rows[row][end] = T::from_paint(value.as_f64()?),
            Self::Color(rows) => {
                rows[row][end] = value.as_color()?.premultiplied_rgba().map(T::from_paint);
            }
        }
        Some(())
    }

    fn reuse(&mut self, row: usize, previous: usize) {
        match self {
            Self::Number(rows) => rows[row] = rows[previous],
            Self::Color(rows) => rows[row] = rows[previous],
        }
    }
}

/// Prepared paint programs for multiple buckets at a fixed starting zoom.
///
/// Enable the `paint-columns` feature to use this API. For mixed or nullable
/// outputs use [`crate::plan::PropertyScan`].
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
    /// Returns an error for non-finite zooms, unsupported outputs or an
    /// endpoint count other than 1 or 2. Fractional zooms are preserved.
    pub fn new(plan: &'a PropertyPlan, env: &'a Environment<'a>) -> Result<Self, PaintError> {
        let z = env.globals.zoom;
        if !matches!(N, 1 | 2) {
            return Err(PaintError::EndpointCount);
        }
        if !z.is_finite() {
            return Err(PaintError::InvalidZoom);
        }
        for i in 0..plan.output_count() {
            plan.paint_type(i).ok_or(PaintError::UnsupportedOutput(i))?;
        }
        let endpoints = core::array::from_fn(|i| plan.scan_with_width(z + i as f64, 0));
        Ok(Self { env, endpoints, cache: RowCache::default() })
    }

    /// Write a bucket in selection order with its own fallback tile for spatial expressions.
    /// Supply one column per output in plan order. Each column needs exactly
    /// one row per input feature. Shape and type errors leave buffers untouched.
    /// Discard the batch after an invalid value or a dishonest iterator length,
    /// since some rows may already have been written. Filtering is up to the caller.
    pub fn write<'f, T: PaintComponent>(
        &mut self,
        tile: Option<CanonicalTileId>,
        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>)>,
        columns: &mut [PaintColumn<'_, N, T>],
    ) -> Result<(), PaintError> {
        self.write_impl(tile, rows, true, columns)
    }

    fn write_impl<'f, T: PaintComponent>(
        &mut self,
        tile: Option<CanonicalTileId>,
        rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>)>,
        direct: bool,
        columns: &mut [PaintColumn<'_, N, T>],
    ) -> Result<(), PaintError> {
        let plan = self.endpoints[0].plan;
        let len = rows.len();
        if columns.len() != plan.output_count() {
            return Err(PaintError::ColumnCount);
        }
        for (i, column) in columns.iter().enumerate() {
            let kind = match column {
                PaintColumn::Number(_) => PaintType::Number,
                PaintColumn::Color(_) => PaintType::Color,
            };
            if plan.paint_type(i) != Some(kind) {
                return Err(PaintError::ColumnType(i));
            }
            if column.len() != len {
                return Err(PaintError::ColumnLength(i));
            }
        }
        if columns.is_empty() {
            return Ok(());
        }
        let z = self.env.globals.zoom;
        let mut ctx = self.env.context();
        ctx.canonical = tile;
        let endpoints = &mut self.endpoints;
        let cache = &mut self.cache;
        // Offsets refer to the current caller's buffers, even when two writes
        // happen to share the same tag table. Keep only the allocated storage.
        cache.clear();
        let mut written = 0;
        for (row, (feature, state)) in rows.enumerate() {
            if row >= len {
                return Err(PaintError::RowCount);
            }
            written += 1;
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
                rows.write_columns(&ctx, bound, row, end, direct, columns)?;
            }
        }
        if written != len {
            return Err(PaintError::RowCount);
        }
        Ok(())
    }
}

impl PropertyRows<'_> {
    // Consume each result immediately, without staging a row of Values.
    fn write_columns<const N: usize, T: PaintComponent>(
        &mut self,
        ctx: &EvalContext<'_>,
        bound: bool,
        row: usize,
        end: usize,
        direct: bool,
        columns: &mut [PaintColumn<'_, N, T>],
    ) -> Result<(), PaintError> {
        for (index, (column, &output)) in columns.iter_mut().zip(&self.plan.outputs).enumerate() {
            let invalid = PaintError::InvalidValue { row, column: index };
            let i = match output {
                Output::Direct(i) => {
                    column.write(row, end, &self.plan.direct[i].evaluate(ctx)).ok_or(invalid)?;
                    continue;
                }
                Output::Expression(i) => i,
            };
            let program = &self.plan.programs[i];
            if let Some(slot) = program.shared
                && let Some(value) = &self.shared[slot]
            {
                column.write(row, end, value).ok_or(invalid)?;
                continue;
            }
            let state = &mut self.states[i];
            // Shared outputs and memoized programs still need their cache entry.
            let cached = match program.memo {
                Memo::None => false,
                Memo::Tag(_) => bound,
                Memo::Camera => true,
            };
            if direct && program.shared.is_none() && !cached {
                match self.programs[i].paint_sample(ctx, &mut state.bindings) {
                    Some(PaintSample::Number(n)) => {
                        let PaintColumn::Number(v) = column else { return Err(invalid) };
                        v[row][end] = T::from_paint(n);
                    }
                    Some(PaintSample::Color(c)) => {
                        let PaintColumn::Color(v) = column else { return Err(invalid) };
                        v[row][end] = c.map(T::from_paint);
                    }
                    None => {
                        // An unsupported expression or a failed VM guard takes
                        // the usual tree/default path without retrying the VM.
                        let value = program.expr.with_default(program.expr.eval_tree(ctx));
                        column.write(row, end, &value).ok_or(invalid)?;
                    }
                }
                continue;
            }
            let value = program.value(&self.programs[i], state, ctx, bound, &self.tags);
            column.write(row, end, &value).ok_or(invalid)?;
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

#[cfg(feature = "internal-testing")]
pub use benchmark::*;

#[cfg(feature = "internal-testing")]
mod benchmark {
    use super::*;
    /// How the benchmark obtains each scalar before writing its destination column.
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub enum PaintMode {
        /// Use the same Value results as a property scan.
        Values,
        /// Write unshared VM numbers and colors without constructing a Value.
        Direct,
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
        write_paint_rows(plan, env, None, rows, PaintMode::Direct, columns);
    }

    /// Evaluate already selected features held in a renderer bucket. Each row
    /// borrows the feature and any state, and geometry uses the supplied fallback tile.
    /// As in [`write_paint_columns`], the output buffers must match the plan and row count.
    pub fn write_paint_rows<'a, const N: usize, T: PaintComponent>(
        plan: &PropertyPlan,
        env: &Environment<'_>,
        tile: Option<CanonicalTileId>,
        rows: impl ExactSizeIterator<Item = (&'a Feature, Option<&'a Object>)>,
        mode: PaintMode,
        columns: &mut [PaintColumn<'_, N, T>],
    ) {
        BenchmarkScan::new(plan, env).write(tile, rows, mode, columns);
    }

    /// Compatibility adapter for the two benchmark paths.
    pub struct BenchmarkScan<'a, const N: usize>(PaintScan<'a, N>);
    impl<'a, const N: usize> BenchmarkScan<'a, N> {
        /// Prepare the benchmark plan.
        pub fn new(plan: &'a PropertyPlan, env: &'a Environment<'a>) -> Self {
            Self(PaintScan::new(plan, env).unwrap())
        }
        /// Evaluate a benchmark bucket.
        pub fn write<'f, T: PaintComponent>(
            &mut self,
            tile: Option<CanonicalTileId>,
            rows: impl ExactSizeIterator<Item = (&'f Feature, Option<&'f Object>)>,
            mode: PaintMode,
            columns: &mut [PaintColumn<'_, N, T>],
        ) {
            self.0.write_impl(tile, rows, mode == PaintMode::Direct, columns).unwrap();
        }
    }
}
