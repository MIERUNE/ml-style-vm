//! A row in the caller's output is the storage for an already evaluated
//! combination of tag values. Its offset is only valid during this call.
use super::{FilterPlan, FilterWorker};
use crate::hash::Entry;
use crate::{EvalContext, Feature, Properties, hash::HashMap};
use crate::{GeometryType, TagTable};
use alloc::boxed::Box;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

const MAX_KEYS: usize = 12;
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

impl Scratch {
    fn bind(&mut self, table: &Arc<TagTable>, inputs: &Inputs, bits: usize, geometry_bits: usize) {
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
        if bits * inputs.keys.len() + geometry_bits <= 64 {
            self.shifts.extend(self.slots.iter().map(|slot| slot.map_or(64, |i| (i * bits + geometry_bits) as u8)));
        }
    }
}

fn stop_sampling(i: usize, unique: usize, width: usize) -> bool {
    (i == EARLY_SAMPLE && width <= 16 && unique == i) || (i == SAMPLE && unique > 3 * SAMPLE / 4)
}

// The last valid pair wins. Use the dictionary length for a missing value.
fn value_index(tags: &[[u32; 2]], slots: &[Option<usize>], missing: usize) -> usize {
    tags.iter()
        .rev()
        .find_map(|&[k, v]| {
            let value = v as usize;
            (slots.get(k as usize) == Some(&Some(0)) && value < missing).then_some(value)
        })
        .unwrap_or(missing)
}

// Keep the dictionary-indexed loop separate from the general hash lookup.
#[inline(never)]
fn one_key<'a>(
    run: &'a [Feature],
    table: &crate::TagTable,
    slots: &[Option<usize>],
    seen: &mut Vec<usize>,
    rows: &mut [bool],
    width: usize,
    evaluate: &mut impl FnMut(&'a Feature, &mut [bool]),
) -> (usize, usize) {
    let missing = table.values.len();
    seen.clear();
    seen.resize(missing + 1, usize::MAX);
    let mut unique = 0;
    let mut done = 0;
    let mut copied = 0;
    for (i, feature) in run.iter().enumerate() {
        if stop_sampling(i, unique, width) {
            break;
        }
        let Properties::Tags(crate::TagRange { start, end, .. }) = feature.properties else { unreachable!() };
        let Some(tags) = table.pairs(start, end) else { break };
        let index = value_index(tags, slots, missing);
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
    run: &'a [Feature],
    table: &crate::TagTable,
    rows: &mut [bool],
    width: usize,
    evaluate: &mut impl FnMut(&'a Feature, &mut [bool], K),
    seen: &mut HashMap<K, usize>,
    key_for: impl Fn(&Feature, &[[u32; 2]]) -> Option<K>,
) -> (usize, usize) {
    let mut done = 0;
    let mut copied = 0;
    seen.clear();
    seen.reserve(EARLY_SAMPLE);
    for (i, f) in run.iter().enumerate() {
        // Narrow plans need frequent hits to repay the lookup.
        // Give wider, more expensive plans the full sample.
        if stop_sampling(i, seen.len(), width) {
            break;
        }
        let Properties::Tags(crate::TagRange { start, end, .. }) = f.properties else { unreachable!() };
        let Some(tags) = table.pairs(start, end) else { break };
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
    /// Evaluate every filter for each feature using the globals, tile and images from `ctx`.
    /// The feature and its state in `ctx` are ignored. For per-feature state, use
    /// [`Self::scan`] with [`super::FilterScan::evaluate_with_state`].
    /// Results are in feature order, with one row in filter order per feature.
    /// Returns the number of rows copied from an identical input in this call.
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
    /// plan.evaluate_many(&EvalContext::default(), &features, &mut rows);
    /// assert_eq!(rows, [true, false]);
    /// ```
    ///
    /// # Panics
    /// Panics unless `out.len() == features.len() * number_of_filters`.
    pub fn evaluate_many(&self, ctx: &EvalContext, features: &[Feature], out: &mut [bool]) -> usize {
        self.worker(ctx.environment.globals.zoom).evaluate_many(ctx, features, out)
    }
}

impl FilterWorker {
    // Stream hits from the first dictionary without writing a feature-by-filter
    // matrix. The caller resumes ordinary evaluation at the returned index.
    pub(crate) fn visit_matching_prefix(
        &mut self,
        ctx: &EvalContext,
        features: &[Feature],
        visit: &mut impl FnMut(usize, &[bool]),
    ) -> usize {
        let mut current = EvalContext { feature: None, ..ctx.clone() };
        self.visit_cached_rows::<false, _>(
            features,
            |f| &f.properties,
            |plan, cache, feature, row| {
                current.set_feature(feature);
                plan.evaluate_local(&current, row, Some(cache));
            },
            visit,
        )
    }

    // A tag-cache hit only needs properties. Construct a temporary feature on a miss.
    pub(crate) fn visit_matching_inputs<T>(
        &mut self,
        ctx: &EvalContext,
        features: &[T],
        parts: &impl Fn(&T) -> (&Properties, GeometryType),
        visit: &mut impl FnMut(usize, &[bool]),
    ) -> usize {
        self.visit_cached_rows::<true, _>(
            features,
            |f| parts(f).0,
            |plan, cache, item, row| {
                let (properties, kind) = parts(item);
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|p| p.owned_features += 1);
                let feature = Feature::new(properties.clone()).with_geometry_type(kind);
                plan.evaluate_local(&EvalContext { feature: Some(&feature), ..ctx.clone() }, row, Some(cache));
            },
            visit,
        )
    }

    fn visit_cached_rows<'a, const BORROWED: bool, T>(
        &mut self,
        features: &'a [T],
        properties: impl Fn(&'a T) -> &'a Properties,
        mut evaluate_row: impl FnMut(&super::Interval, &mut super::ScanCache, &'a T, &mut [bool]),
        visit: &mut impl FnMut(usize, &[bool]),
    ) -> usize {
        let plan = &*self.plan;
        let width = plan.filter_count();
        if features.len() < SAMPLE || width > SHORT_ROW {
            return 0;
        }
        let Properties::Tags(first) = properties(&features[0]) else { return 0 };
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
        scratch.bind(table, inputs, (usize::BITS - missing.leading_zeros()) as usize, 0);
        let direct = missing < MAX_DENSE_VALUES
            && missing <= features.len().saturating_mul(4)
            && !scratch.slots.contains(&Some(1));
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
        for (i, feature) in features.iter().enumerate() {
            // On high-cardinality inputs prefer a single contiguous feature buffer.
            if BORROWED && stop_sampling(i, misses, width) {
                return i;
            }
            let Properties::Tags(range) = properties(feature) else { return i };
            if !Arc::ptr_eq(range.table(), table) {
                return i;
            }
            let Some(tags) = table.pairs(range.start, range.end) else { return i };
            let mut evaluate = || {
                let mut row = [false; SHORT_ROW];
                misses += 1;
                evaluate_row(plan, &mut self.cache, feature, &mut row[..width]);
                row
            };
            let row = if direct {
                let index = value_index(tags, &scratch.slots, missing);
                *scratch.single[index].get_or_insert_with(evaluate)
            } else {
                let mut ids = [0u16; 2];
                for &[k, v] in tags {
                    if let Some(&Some(slot)) = scratch.slots.get(k as usize)
                        && (v as usize) < missing
                    {
                        ids[slot] = v as u16 + 1;
                    }
                }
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
        features.len()
    }

    /// Like [FilterPlan::evaluate_many], retaining worker-local dictionary bindings
    /// across chunks. Copied rows always come from the current call.
    ///
    /// # Panics
    /// Panics unless the output has one boolean per feature and filter.
    pub fn evaluate_many(&mut self, ctx: &EvalContext, features: &[Feature], out: &mut [bool]) -> usize {
        let plan = &*self.plan;
        let width = plan.filter_count();
        assert_eq!(features.len().checked_mul(width), Some(out.len()));
        if width == 0 || features.is_empty() {
            return 0;
        }
        let mut current = EvalContext { feature: None, ..ctx.clone() };
        let mut evaluate = |cache: &mut super::ScanCache, f, row: &mut [bool]| {
            current.set_feature(f);
            plan.evaluate_local(&current, row, Some(cache));
        };
        let mut copied = 0;
        let mut offset = 0;
        for run in features.chunk_by(|a, b| match (&a.properties, &b.properties) {
            (Properties::Tags(a), Properties::Tags(b)) => Arc::ptr_eq(a.table(), b.table()),
            (Properties::Object(_), Properties::Object(_)) => true,
            _ => false,
        }) {
            let len = run.len() * width;
            let rows = &mut out[offset..offset + len];
            offset += len;
            let mut done = 0;
            if (run.len() >= SAMPLE || (width >= 8 && run.len() >= EARLY_SAMPLE))
                && let Properties::Tags(crate::TagRange { table, .. }) = &run[0].properties
                && table.keys.len() <= 1024
                && table.values.len() <= u32::MAX as usize
                && let Some(inputs) = plan.batch_inputs.get_or_init(|| Inputs::collect(plan))
            {
                let bits = (usize::BITS - table.values.len().leading_zeros()) as usize;
                let geometry_bits = 2 * usize::from(inputs.geometry);
                let scratch = self.many.get_or_insert_with(Box::default);
                scratch.bind(table, inputs, bits, geometry_bits);
                let slots = &scratch.slots;
                // With a single property, dictionary indices can address rows
                // directly. Limit initialization for sparse or small samples.
                if inputs.keys.len() == 1
                    && !inputs.geometry
                    && table.values.len() < MAX_DENSE_VALUES
                    && table.values.len() <= run.len().saturating_mul(2)
                {
                    let (written, reused) =
                        one_key(run, table, slots, &mut scratch.dense, rows, width, &mut |f, row| {
                            evaluate(&mut self.cache, f, row)
                        });
                    done = written;
                    copied += reused;
                } else {
                    let (written, reused) = if bits * inputs.keys.len() + geometry_bits <= 64 {
                        // Zero denotes a missing tag. Index + 1 fits even when the
                        // dictionary length is a power of two. No bits are truncated.
                        let field = (1u64 << bits) - 1;
                        let shifts = &scratch.shifts;
                        let dispatch = plan.dispatch.as_ref().and_then(|(name, groups)| {
                            if !plan.zooms.contains(&ctx.environment.globals.zoom)
                                || !ctx.environment.globals.zoom.is_finite()
                                || table.values.len() >= MAX_DENSE_VALUES
                            {
                                return None;
                            }
                            let slot = inputs.keys.iter().position(|k| k.as_ref() == name)?;
                            Some((slot * bits + geometry_bits, groups))
                        });
                        // Dispatch depends only on the plan and value dictionary. The
                        // selected group still runs against the current feature and zoom.
                        let cache = &mut scratch.groups;
                        if dispatch.is_some() && cache.is_empty() {
                            cache.resize(table.values.len() + 1, None);
                        }
                        let mut local = EvalContext { feature: None, ..ctx.clone() };
                        memoize(
                            run,
                            table,
                            rows,
                            width,
                            &mut |f, row, packed: u64| {
                                let Some((shift, groups)) = dispatch else {
                                    evaluate(&mut self.cache, f, row);
                                    return;
                                };
                                let index = ((packed >> shift) & field) as usize;
                                let group = cache[index].get_or_insert_with(|| {
                                    let value = if index == 0 {
                                        crate::PropertyRef::Null
                                    } else {
                                        table.values[index - 1].as_property_ref()
                                    };
                                    value.equality_key().and_then(|k| groups.get(&k).cloned())
                                });
                                local.set_feature(f);
                                row.fill(false);
                                #[cfg(feature = "internal-filter-profile")]
                                crate::filter_profile::update(|p| p.before_dispatch += plan.filters.len());
                                plan.common.run(&plan.filters, &local, f, row, Some(&mut self.cache));
                                if let Some(g) = group {
                                    g.run(&plan.filters, &local, f, row, Some(&mut self.cache));
                                }
                            },
                            &mut scratch.packed,
                            |f, tags| {
                                let mut key = if inputs.geometry {
                                    match f.geometry_type {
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
                                        key = (key & !(field << shift)) | ((u64::from(v) + 1) << shift);
                                    }
                                }
                                Some(key)
                            },
                        )
                    } else {
                        memoize(
                            run,
                            table,
                            rows,
                            width,
                            &mut |f, row, _| evaluate(&mut self.cache, f, row),
                            &mut scratch.wide,
                            |f, tags| {
                                let mut values = [u32::MAX; MAX_KEYS];
                                // As in Properties::get, the last valid tag for a key wins.
                                for pair in tags {
                                    if let Some(&Some(slot)) = slots.get(pair[0] as usize)
                                        && (pair[1] as usize) < table.values.len()
                                    {
                                        values[slot] = pair[1];
                                    }
                                }
                                Some((values, if inputs.geometry { f.geometry_type } else { None }))
                            },
                        )
                    };
                    done = written;
                    copied += reused;
                }
            }
            for (f, row) in run[done / width..].iter().zip(rows[done..].chunks_exact_mut(width)) {
                evaluate(&mut self.cache, f, row);
            }
        }
        copied
    }
}
