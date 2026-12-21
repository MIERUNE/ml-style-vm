//! Experiment for matched paint rows. Only built with internal-testing.
use super::{Environment, EvalContext, Feature, MAX_ROWS, Output, PropertyPlan, PropertyRows, RowCache, Value};
use crate::Object;
use alloc::sync::Arc;

/// One caller-owned column. Each row holds either z or the pair (z, z + 1).
pub enum PaintColumn<'a, const N: usize> {
    /// One numeric paint value per zoom endpoint, in selection order.
    Number(&'a mut [[f32; N]]),
    /// Premultiplied sRGB channels followed by alpha.
    Color(&'a mut [[[f32; 4]; N]]),
}

impl<const N: usize> PaintColumn<'_, N> {
    fn len(&self) -> usize {
        match self {
            Self::Number(rows) => rows.len(),
            Self::Color(rows) => rows.len(),
        }
    }

    fn write(&mut self, row: usize, end: usize, value: &Value) {
        match self {
            Self::Number(rows) => rows[row][end] = value.as_f64().expect("numeric paint") as f32,
            Self::Color(rows) => {
                rows[row][end] = value.as_color().expect("color paint").premultiplied_rgba().map(|v| v as f32);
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
/// The matcher has already selected features at the tile zoom.
pub fn write_paint_columns<'a, const N: usize>(
    plan: &PropertyPlan,
    env: &Environment<'_>,
    features: &[Feature],
    indices: &[usize],
    mut state: impl FnMut(usize) -> Option<&'a Object>,
    columns: &mut [PaintColumn<'_, N>],
) {
    assert!(matches!(N, 1 | 2) && env.globals.zoom.is_finite());
    assert_eq!(columns.len(), plan.output_count());
    assert!(columns.iter().all(|column| column.len() == indices.len()));
    if indices.is_empty() || columns.is_empty() {
        return;
    }
    let z = env.globals.zoom;
    let mut endpoints: [_; N] = core::array::from_fn(|i| plan.scan_with_width(z + i as f64, 0));
    let mut ctx = env.context();
    let mut cache = RowCache::default();
    for (row, &id) in indices.iter().enumerate() {
        let feature = &features[id];
        ctx.set_feature(feature);
        ctx.set_feature_state(state(id));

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
            rows.write_columns(&ctx, bound, row, end, columns);
        }
    }
}

impl PropertyRows<'_> {
    // Consume each result immediately, without staging a row of Values.
    fn write_columns<const N: usize>(
        &mut self,
        ctx: &EvalContext<'_>,
        bound: bool,
        row: usize,
        end: usize,
        columns: &mut [PaintColumn<'_, N>],
    ) {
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
            let state = &mut self.states[i];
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
