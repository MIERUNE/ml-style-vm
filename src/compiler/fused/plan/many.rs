//! A row in the caller's output is the storage for an already evaluated
//! combination of tag values. Its offset is only valid during this call.
use super::{FilterPlan, FilterWorker};
use crate::expr::ScanInput;
use crate::hash::Entry;
use crate::{EvalContext, Feature, Properties, hash::HashMap};
use crate::{GeometryType, TagTable};
use alloc::boxed::Box;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

const MAX_KEYS: usize = 16;
const MAX_ROWS: usize = 1024;
const SAMPLE: usize = 32;
const EARLY_SAMPLE: usize = 8;
const MAX_DENSE_VALUES: usize = 8192;
const SHORT_ROW: usize = 4;
type Decisions = [bool; SHORT_ROW];

#[derive(Debug)]
pub(super) struct Inputs {
    keys: Vec<Arc<str>>,
    geometry: bool,
}

impl Inputs {
    fn collect(plan: &super::Interval) -> Option<Self> {
        let mut keys = Vec::new();
        let mut geometry = false;
        for f in &plan.filters {
            // Reject dynamic property names, feature IDs, geometry coordinates
            // and other per-feature inputs we cannot represent by tag indices.
            let inputs = f.filter_inputs()?;
            geometry |= inputs.geometry_type;
            for key in inputs.properties {
                if !keys.contains(&key) {
                    if keys.len() == MAX_KEYS {
                        return None;
                    }
                    keys.push(key);
                }
            }
        }
        Some(Self { keys, geometry })
    }
}

type WideKey = ([u32; MAX_KEYS], Option<GeometryType>);

// Only the last dictionary binding and its plan groups survive a run. Row
// offsets are local to the caller's output and must be reset on every run.
#[derive(Default)]
pub(super) struct Scratch {
    table: Weak<TagTable>,
    slots: Vec<Option<usize>>,
    shifts: Vec<u8>,
    // Unseen, known miss, or a group shared with the immutable plan.
    groups: Vec<Option<Option<Arc<super::Group>>>>,
    dense: Vec<usize>,
    // Short plans can visit passing features immediately. These rows hold
    // filter decisions, independent of any caller-provided output matrix.
    single: Vec<Option<Decisions>>,
    pairs: Vec<(u32, Decisions)>,
    packed: HashMap<u64, usize>,
    wide: HashMap<WideKey, usize>,
}

// Zero represents a missing property. Values are one-based so that a
// dictionary of length 2^k needs k + 1 bits per property.
#[derive(Clone, Copy)]
struct PackedFields {
    bits: usize,
    geometry_bits: usize,
}

impl PackedFields {
    fn new(values: usize, geometry: bool) -> Self {
        Self { bits: (usize::BITS - values.leading_zeros()) as usize, geometry_bits: 2 * usize::from(geometry) }
    }

    fn fits(self, keys: usize) -> bool {
        self.bits * keys + self.geometry_bits <= 64
    }

    fn shift(self, slot: usize) -> u8 {
        (slot * self.bits + self.geometry_bits) as u8
    }

    fn mask(self) -> u64 {
        (1u64 << self.bits) - 1
    }

    #[inline]
    fn replace(self, key: u64, shift: u8, value: u32) -> u64 {
        (key & !(self.mask() << shift)) | ((u64::from(value) + 1) << shift)
    }

    #[inline]
    fn index(self, key: u64, shift: u8) -> usize {
        ((key >> shift) & self.mask()) as usize
    }
}

#[cfg(kani)]
mod proofs;

impl Scratch {
    fn bind(&mut self, table: &Arc<TagTable>, inputs: &Inputs, fields: PackedFields) {
        if self.table.as_ptr() == Arc::as_ptr(table) {
            return;
        }
        self.table = Arc::downgrade(table);
        self.groups.clear();
        self.slots.clear();
        let keys = inputs.keys.iter().enumerate().map(|(i, k)| (k.as_ref(), Some(i)));
        if !table.bind_indexed(&mut self.slots, None, keys, inputs.keys.len()) {
            self.slots.extend(table.keys.iter().map(|k| inputs.keys.iter().position(|key| key == k)));
        }
        self.shifts.clear();
        if fields.fits(inputs.keys.len()) {
            self.shifts.extend(self.slots.iter().map(|slot| slot.map_or(64, |i| fields.shift(i))));
        }
    }
}

fn stop_sampling(i: usize, unique: usize, width: usize) -> bool {
    (i == EARLY_SAMPLE && width <= 16 && unique == i) || (i == SAMPLE && unique > 3 * SAMPLE / 4)
}

fn value_index(table: &TagTable, tags: &[[u32; 2]], slots: &[Option<usize>]) -> usize {
    table.last_value_index(tags, |k| slots.get(k) == Some(&Some(0))).unwrap_or(table.values.len())
}

// Keep the dictionary-indexed loop separate from the general hash lookup.
#[inline(never)]
fn one_key<'a>(
    run: impl Iterator<Item = ScanInput<'a>>,
    table: &crate::TagTable,
    slots: &[Option<usize>],
    seen: &mut Vec<usize>,
    rows: &mut [bool],
    width: usize,
    evaluate: &mut impl FnMut(ScanInput<'a>, &mut [bool]),
) -> (usize, usize) {
    let missing = table.values.len();
    seen.clear();
    seen.resize(missing + 1, usize::MAX);
    let mut unique = 0;
    let mut done = 0;
    let mut copied = 0;
    for (i, feature) in run.enumerate() {
        if stop_sampling(i, unique, width) {
            break;
        }
        let Properties::Tags(crate::TagRange { start, end, .. }) = feature.properties() else { break };
        let Some(tags) = table.pairs(*start, *end) else { break };
        let index = value_index(table, tags, slots);
        let previous = &mut seen[index];
        if *previous == usize::MAX {
            evaluate(feature, &mut rows[done..done + width]);
            *previous = done;
            unique += 1;
        } else {
            rows.copy_within(*previous..*previous + width, done);
            copied += 1;
        }
        done += width;
    }
    (done, copied)
}

fn memoize<'a, K: Copy + Eq + core::hash::Hash>(
    run: impl Iterator<Item = ScanInput<'a>>,
    table: &crate::TagTable,
    rows: &mut [bool],
    width: usize,
    evaluate: &mut impl FnMut(ScanInput<'a>, &mut [bool], K),
    seen: &mut HashMap<K, usize>,
    key_for: impl Fn(ScanInput<'a>, &[[u32; 2]]) -> Option<K>,
) -> (usize, usize) {
    let mut done = 0;
    let mut copied = 0;
    seen.clear();
    seen.reserve(EARLY_SAMPLE);
    for (i, f) in run.enumerate() {
        // Narrow plans need frequent hits to repay the lookup.
        // Give wider, more expensive plans the full sample.
        if stop_sampling(i, seen.len(), width) {
            break;
        }
        let Properties::Tags(crate::TagRange { start, end, .. }) = f.properties() else { break };
        let Some(tags) = table.pairs(*start, *end) else { break };
        let Some(key) = key_for(f, tags) else { break };
        let room = seen.len() < MAX_ROWS;
        match seen.entry(key) {
            Entry::Occupied(entry) => {
                let previous = *entry.get();
                rows.copy_within(previous..previous + width, done);
                copied += 1;
            }
            Entry::Vacant(entry) => {
                evaluate(f, &mut rows[done..done + width], key);
                if room {
                    entry.insert(done);
                }
            }
        }
        done += width;
    }
    (done, copied)
}

impl FilterPlan {
    /// Evaluate every filter for each feature using the environment from `ctx`.
    /// The feature and its state in `ctx` never apply to the batch.
    /// Results are in feature order, with one row in filter order per feature.
    /// Filters see the environment's filter zoom, as in [`Self::evaluate`].
    ///
    /// Reuse is confined to a contiguous run sharing one MVT dictionary.
    /// Object properties, unsupported filters and high-cardinality inputs
    /// use the same evaluation path as [`Self::evaluate`].
    ///
    /// ```
    /// use ml_style_vm::{EvalContext, Feature, GeometryType, plan::FilterPlan, compile_filter};
    /// use serde_json::json;
    /// use std::sync::Arc;
    ///
    /// let points = compile_filter(&json!(["==", ["geometry-type"], "Point"]), None).unwrap();
    /// let plan = FilterPlan::new(&[Arc::new(points)]);
    /// let features = [GeometryType::Point, GeometryType::LineString].map(|ty| Feature::default().with_geometry_type(ty));
    /// let mut rows = [false; 2];
    /// plan.evaluate_many(&EvalContext::default(), &features, &mut rows).unwrap();
    /// assert_eq!(rows, [true, false]);
    /// ```
    ///
    /// # Errors
    /// Even for an empty batch, returns [`super::ScanError::FeatureStateRequired`]
    /// if any filter reads feature state, otherwise [`super::ScanError::MissingEvaluator`]
    /// if a filter needs geometry. Neither error writes to `out`. Use [`Self::scan`]
    /// with [`super::FilterScan::evaluate_with_state`] or [`super::FilterScan::evaluate_spatial`].
    ///
    /// # Panics
    /// Panics unless `out.len() == features.len() * number_of_filters`.
    pub fn evaluate_many(
        &self,
        ctx: &EvalContext,
        features: &[Feature],
        out: &mut [bool],
    ) -> Result<super::FilterStats, super::ScanError> {
        super::ScanError::check_batch(self.inputs)?;
        let ctx = super::at_filter_zoom(ctx);
        Ok(super::FilterStats::copied(self.worker(ctx.environment.globals.zoom).evaluate_many(&ctx, features, out)))
    }
}

impl FilterWorker {
    // Stream hits from the first dictionary without writing a feature-by-filter
    // matrix. The caller resumes ordinary evaluation at the returned index.
    pub(crate) fn visit_matching_prefix<'a>(
        &mut self,
        ctx: &EvalContext<'a>,
        len: usize,
        at: impl Fn(usize) -> ScanInput<'a>,
        visit: &mut impl FnMut(usize, &[bool]),
    ) -> usize {
        let mut current = ctx.clone();
        let plan = &*self.plan;
        let width = plan.filter_count();
        if len < SAMPLE || width > SHORT_ROW {
            return 0;
        }
        let Properties::Tags(first) = at(0).properties() else { return 0 };
        let table = first.table();
        let missing = table.values.len();
        let Some(inputs) = plan.batch_inputs.get_or_init(|| Inputs::collect(plan)) else { return 0 };
        if inputs.geometry
            || !(1..=2).contains(&inputs.keys.len())
            || table.keys.len() > 1024
            || missing >= u16::MAX as usize
        {
            return 0;
        }
        let scratch = self.many.get_or_insert_with(Box::default);
        scratch.bind(table, inputs, PackedFields::new(missing, false));
        let direct =
            missing < MAX_DENSE_VALUES && missing <= len.saturating_mul(4) && !scratch.slots.contains(&Some(1));
        if direct {
            scratch.single.clear();
            scratch.single.resize(missing + 1, None);
        } else {
            // The two 16-bit indices include zero for absent tags. The size
            // check above reserves u32::MAX as an impossible pair.
            scratch.pairs.clear();
            scratch.pairs.resize(MAX_ROWS, (u32::MAX, [false; SHORT_ROW]));
        }
        let mut misses = 0;
        for i in 0..len {
            let feature = at(i);
            // Avoid probing the cache on high-cardinality matcher inputs.
            if matches!(feature, ScanInput::Filter(..)) && stop_sampling(i, misses, width) {
                return i;
            }
            let Properties::Tags(range) = feature.properties() else { return i };
            if !Arc::ptr_eq(range.table(), table) {
                return i;
            }
            let Some(tags) = table.pairs(range.start, range.end) else { return i };
            let mut evaluate = || {
                let mut row = [false; SHORT_ROW];
                misses += 1;
                current.set_input(feature);
                plan.evaluate_local(&current, &mut row[..width], Some(&mut self.cache), None);
                row
            };
            let row = if direct {
                let index = value_index(table, tags, &scratch.slots);
                *scratch.single[index].get_or_insert_with(evaluate)
            } else {
                let mut ids = [0u16; 2];
                table.visit_bound_pairs(tags, &scratch.slots, |slot, v| ids[slot] = v as u16 + 1);
                let key = u32::from(ids[0]) | (u32::from(ids[1]) << 16);
                // Direct-mapped cache. Collisions evict a row, never alias it.
                let index = key.wrapping_mul(0x9e37_79b9) >> (32 - MAX_ROWS.ilog2());
                let entry = &mut scratch.pairs[index as usize];
                if entry.0 != key {
                    *entry = (key, evaluate());
                }
                entry.1
            };
            if row != [false; SHORT_ROW] {
                visit(i, &row[..width]);
            }
        }
        len
    }

    /// Like [FilterPlan::evaluate_many], retaining worker-local dictionary bindings
    /// across chunks. Copied rows always come from the current call.
    ///
    /// # Panics
    /// Panics unless the output has one boolean per feature and filter.
    pub fn evaluate_many(&mut self, ctx: &EvalContext, features: &[Feature], out: &mut [bool]) -> usize {
        self.evaluate_rows(ctx, None, features.len(), |i| ScanInput::Full(&features[i]), out)
    }

    pub(crate) fn evaluate_rows<'a>(
        &mut self,
        ctx: &EvalContext<'a>,
        host: Option<&crate::spatial::SpatialRow>,
        len: usize,
        at: impl Fn(usize) -> ScanInput<'a>,
        out: &mut [bool],
    ) -> usize {
        let plan = &*self.plan;
        let width = plan.filter_count();
        assert_eq!(len.checked_mul(width), Some(out.len()));
        if width == 0 || len == 0 {
            return 0;
        }
        let mut current = ctx.clone();
        let mut evaluate = |cache: &mut super::ScanCache, f, row: &mut [bool]| {
            current.set_input(f);
            plan.evaluate_local(&current, row, Some(cache), host);
        };
        let mut copied = 0;
        let mut start = 0;
        while start < len {
            let first = at(start).properties();
            let mut end = start + 1;
            while end < len
                && match (first, at(end).properties()) {
                    (Properties::Tags(a), Properties::Tags(b)) => Arc::ptr_eq(a.table(), b.table()),
                    (Properties::Object(_), Properties::Object(_)) => true,
                    _ => false,
                }
            {
                end += 1;
            }
            let run = (start..end).map(&at);
            let rows = &mut out[start * width..end * width];
            start = end;
            let mut done = 0;
            if (run.len() >= SAMPLE || (width >= 8 && run.len() >= EARLY_SAMPLE))
                && let Properties::Tags(crate::TagRange { table, .. }) = first
                && table.keys.len() <= 1024
                && table.values.len() <= u32::MAX as usize
                && let Some(inputs) = plan.batch_inputs.get_or_init(|| Inputs::collect(plan))
            {
                let fields = PackedFields::new(table.values.len(), inputs.geometry);
                let scratch = self.many.get_or_insert_with(Box::default);
                scratch.bind(table, inputs, fields);
                let slots = &scratch.slots;
                // With a single property, dictionary indices can address rows
                // directly. Limit initialization for sparse or small samples.
                if inputs.keys.len() == 1
                    && !inputs.geometry
                    && table.values.len() < MAX_DENSE_VALUES
                    && table.values.len() <= run.len().saturating_mul(2)
                {
                    let (written, reused) =
                        one_key(run.clone(), table, slots, &mut scratch.dense, rows, width, &mut |f, row| {
                            evaluate(&mut self.cache, f, row)
                        });
                    done = written;
                    copied += reused;
                } else {
                    let (written, reused) = if fields.fits(inputs.keys.len()) {
                        let shifts = &scratch.shifts;
                        let dispatch = plan.dispatch.as_ref().and_then(|(name, groups)| {
                            if !plan.zooms.contains(&ctx.environment.globals.zoom)
                                || !ctx.environment.globals.zoom.is_finite()
                                || table.values.len() >= MAX_DENSE_VALUES
                            {
                                return None;
                            }
                            let slot = inputs.keys.iter().position(|k| k.as_ref() == name)?;
                            Some((fields.shift(slot), groups))
                        });
                        // Dispatch depends only on the plan and value dictionary. The
                        // selected group still runs against the current feature and zoom.
                        let cache = &mut scratch.groups;
                        if dispatch.is_some() && cache.is_empty() {
                            cache.resize(table.values.len() + 1, None);
                        }
                        let mut local = ctx.clone();
                        memoize(
                            run.clone(),
                            table,
                            rows,
                            width,
                            &mut |f, row, packed: u64| {
                                let Some((shift, groups)) = dispatch else {
                                    evaluate(&mut self.cache, f, row);
                                    return;
                                };
                                let index = fields.index(packed, shift);
                                let group = cache[index].get_or_insert_with(|| {
                                    let value = if index == 0 {
                                        crate::PropertyRef::Null
                                    } else {
                                        table.values[index - 1].as_property_ref()
                                    };
                                    value.equality_key().and_then(|k| groups.get(&k).cloned())
                                });
                                local.set_input(f);
                                row.fill(false);
                                #[cfg(feature = "internal-filter-profile")]
                                crate::filter_profile::update(|p| p.before_dispatch += plan.filters.len());
                                plan.common.run(
                                    &plan.filters,
                                    &local,
                                    f.properties(),
                                    row,
                                    Some(&mut self.cache),
                                    None,
                                );
                                if let Some(g) = group {
                                    g.run(&plan.filters, &local, f.properties(), row, Some(&mut self.cache), None);
                                }
                            },
                            &mut scratch.packed,
                            |f, tags| {
                                let mut key = if inputs.geometry {
                                    match f.geometry_type() {
                                        None => 0u64,
                                        Some(GeometryType::Point) => 1,
                                        Some(GeometryType::LineString) => 2,
                                        Some(GeometryType::Polygon) => 3,
                                        // The key has two bits for the type.
                                        Some(_) => return None,
                                    }
                                } else {
                                    0
                                };
                                for &[k, v] in tags {
                                    if let Some(&shift) = shifts.get(k as usize)
                                        && shift < 64
                                        && (v as usize) < table.values.len()
                                    {
                                        // Replace the field so the last valid tag wins.
                                        key = fields.replace(key, shift, v);
                                    }
                                }
                                Some(key)
                            },
                        )
                    } else {
                        memoize(
                            run.clone(),
                            table,
                            rows,
                            width,
                            &mut |f, row, _| evaluate(&mut self.cache, f, row),
                            &mut scratch.wide,
                            |f, tags| {
                                let mut values = [u32::MAX; MAX_KEYS];
                                table.visit_bound_pairs(tags, slots, |slot, v| values[slot] = v);
                                Some((values, if inputs.geometry { f.geometry_type() } else { None }))
                            },
                        )
                    };
                    done = written;
                    copied += reused;
                }
            }
            for (f, row) in run.skip(done / width).zip(rows[done..].chunks_exact_mut(width)) {
                evaluate(&mut self.cache, f, row);
            }
        }
        copied
    }
}
