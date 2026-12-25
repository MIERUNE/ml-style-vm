//! Plan a single pass over a source layer at a known filter zoom.
use alloc::borrow::ToOwned;
use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
mod many;

use super::{BoundDictionary, FILTERS, FilterBatch, enabled};
use crate::analysis::EqualityKey;
use crate::hash::HashMap;
use crate::plan::ScanError;
use crate::{Dependencies, EvalContext, Expr, Expression, FilterConstraints, Value};
use crate::{Environment, Feature, GeometryType, Properties};
use alloc::{collections::BTreeMap, sync::Arc};
use core::ops::Range;

/// The context at the environment's filter zoom, as filter scans use it.
fn at_filter_zoom<'c, 'a>(ctx: &'c EvalContext<'a>) -> alloc::borrow::Cow<'c, EvalContext<'a>> {
    match ctx.environment.filter_zoom {
        Some(zoom) if zoom.to_bits() != ctx.environment.globals.zoom.to_bits() => {
            let mut ctx = ctx.clone();
            ctx.environment.globals.zoom = zoom;
            alloc::borrow::Cow::Owned(ctx)
        }
        _ => alloc::borrow::Cow::Borrowed(ctx),
    }
}

/// A reusable set of filters in input order. Build once per source layer. The plan shares ownership of the expressions and
/// can outlive the document.
/// The caller selects layers by display zoom separately.
/// For plans containing spatial operators, use [Self::evaluate_spatial] or
/// [FilterScan::evaluate_spatial]. A missing host is detected before changing
/// the output, even if a guard would skip the operator. Batch methods reject
/// state-dependent plans first, including those that also need a host.
///
/// ```
/// use ml_style_vm::{EvalContext, Feature, plan::FilterPlan, compile_filter};
/// use serde_json::json;
///
/// let roads = compile_filter(&json!(["step", ["zoom"], false, 14, ["has", "class"], 17, false]), None).unwrap();
/// let plan = FilterPlan::new(&[std::sync::Arc::new(roads)]);
/// let feature = Feature::default();
/// let mut ctx = EvalContext::new(&feature);
/// ctx.set_zoom(16.);
/// let mut results = [true];
/// plan.evaluate(&ctx, &mut results).unwrap();
/// assert_eq!(results, [false]);
/// ```
#[derive(Debug)]
pub struct FilterPlan {
    pub(crate) filters: Vec<Arc<Expression>>,
    inputs: Dependencies,
    intervals: crate::sync::Mutex<Vec<Arc<Interval>>>,
    static_bounds: crate::sync::OnceLock<Vec<Option<FilterConstraints>>>,
}

type Dispatch = (String, HashMap<EqualityKey, Arc<Group>>);

#[derive(Debug)]
pub(crate) struct Interval {
    filters: Vec<Arc<Expression>>,
    zooms: Range<f64>,
    common: Group,
    dispatch: Option<Dispatch>,
    batch_inputs: crate::sync::OnceLock<Option<many::Inputs>>,
}

#[derive(Default, Debug)]
struct Group {
    indices: Vec<usize>,
    batches: Vec<(Range<usize>, FilterBatch)>,
    sub: Option<Box<Dispatch>>,
}

// Only direct steps are specialized. All other zoom reads use the scan's
// runtime input, including continuous reads inside the selected step arm.
fn restrict_zooms(e: &Expr, z: f64, range: &mut Range<f64>) {
    if let Some((selected, interval)) = crate::compiler::zoom_step(e, z) {
        range.start = range.start.max(interval.start);
        range.end = range.end.min(interval.end);
        restrict_zooms(selected, z, range);
    } else {
        e.each_child(|child| restrict_zooms(child, z, range));
    }
}

enum BoundRef<'a> {
    Borrowed(&'a FilterConstraints),
    Owned(FilterConstraints),
}

impl core::ops::Deref for BoundRef<'_> {
    type Target = FilterConstraints;
    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(c) => c,
            Self::Owned(c) => c,
        }
    }
}

// Pick the property that rules out the most filters in the worst case.
// Each filter counts once, even when many values can select it.
fn dispatch(bounds: &[BoundRef<'_>], filters: &[Arc<Expression>]) -> Option<(String, HashMap<EqualityKey, Group>)> {
    let all: Vec<usize> = (0..bounds.len()).filter(|&i| !bounds[i].is_impossible()).collect();
    dispatch_subset(&all, bounds, filters, None)
}

fn dispatch_subset(
    indices: &[usize],
    bounds: &[BoundRef<'_>],
    filters: &[Arc<Expression>],
    exclude: Option<&str>,
) -> Option<(String, HashMap<EqualityKey, Group>)> {
    // Cap extra index entries across all candidate properties. Keep short
    // compilable lists in their original batches.
    let mut remaining = 4096;
    let mut candidates = BTreeMap::<&str, (usize, HashMap<EqualityKey, Group>)>::new();
    for &i in indices {
        let c = &bounds[i];
        if c.is_impossible() {
            continue;
        }
        for (name, values) in c.finite_properties() {
            if exclude == Some(name) {
                continue;
            }
            if values.len() > 1 {
                if FilterBatch::supports(&filters[i]) || values.len() > remaining {
                    continue;
                }
                remaining -= values.len();
            }
            if values.iter().any(|v| crate::PropertyRef::from(v).equality_key().is_none()) {
                continue;
            }
            let (count, groups) = candidates.entry(name).or_default();
            *count += 1;
            for v in values {
                groups.entry(crate::PropertyRef::from(v).equality_key().unwrap()).or_default().indices.push(i);
            }
        }
    }
    let mut best = None;
    // Require at least two avoided predicates. Prefer the first key on ties.
    let mut saved = 1;
    for (name, (count, groups)) in candidates {
        let n = count - groups.values().map(|g| g.indices.len()).max().unwrap_or(0);
        if n > saved {
            best = Some((name.to_owned(), groups));
            saved = n;
        }
    }
    best
}

/// Worker-local dictionary bindings for one plan. Reuse across features and tiles.
/// A spatial plan requires [Self::evaluate_spatial]. Missing inputs are
/// reported before changing the output.
pub struct FilterScan<'a> {
    inputs: Dependencies,
    worker: FilterWorker,
    environment: Environment<'a>,
}

impl<'a> FilterScan<'a> {
    fn context(&self) -> EvalContext<'a> {
        EvalContext::from(&self.environment)
    }

    /// Evaluate one host row. The output must hold one boolean per filter.
    /// Pass an explicit state, possibly empty, when this plan reads feature state.
    /// Otherwise the call fails with [ScanError::FeatureStateRequired] before evaluation.
    pub fn evaluate_spatial(
        &mut self,
        feature: &Feature,
        state: Option<&crate::Object>,
        row: &crate::spatial::SpatialRow,
        out: &mut [bool],
    ) -> Result<(), ScanError> {
        ScanError::check_spatial_state(self.inputs, state)?;
        let mut ctx = self.context().with_feature(feature);
        ctx.set_feature_state(state);
        self.worker.with_host(&ctx, out, Some(row));
        Ok(())
    }

    /// Filter zooms covered by the current specialization.
    pub fn zoom_range(&self) -> Range<f64> {
        self.worker.plan.zoom_range()
    }

    /// Evaluate one feature in filter order, as in [FilterPlan::evaluate].
    pub fn evaluate(&mut self, feature: &Feature, out: &mut [bool]) -> Result<(), ScanError> {
        self.evaluate_with_state(feature, None, out)
    }

    /// Evaluate one feature with its current state.
    pub fn evaluate_with_state<'f>(
        &mut self,
        feature: &'f Feature,
        state: impl Into<Option<&'f crate::Object>>,
        out: &mut [bool],
    ) -> Result<(), ScanError> {
        ScanError::check_non_spatial(self.inputs)?;
        let mut ctx = self.context().with_feature(feature);
        ctx.set_feature_state(state.into());
        self.worker.evaluate(&ctx, out);
        Ok(())
    }

    /// Evaluate a batch as in [FilterPlan::evaluate_many]. State-dependent filters
    /// require [Self::evaluate_with_state] or [Self::evaluate_spatial] per row.
    ///
    /// # Panics
    /// Panics unless the output has one boolean per feature and filter.
    pub fn evaluate_many(&mut self, features: &[Feature], out: &mut [bool]) -> Result<(), ScanError> {
        ScanError::check_batch(self.inputs)?;
        let ctx = self.context();
        self.worker.evaluate_many(&ctx, features, out);
        Ok(())
    }
}

// Tests check which work the optimizer skips. These counts can change without notice.
#[cfg(feature = "internal-testing")]
#[doc(hidden)]
impl FilterScan<'_> {
    /// Property used to select a filter group at this zoom, if any.
    pub fn dispatch_key(&self) -> Option<&str> {
        self.worker.plan.dispatch.as_ref().map(|(key, _)| key.as_str())
    }

    /// Like [Self::evaluate], returning the number of decisions made without evaluating a filter.
    pub fn evaluate_counted(&mut self, feature: &Feature, out: &mut [bool]) -> Result<usize, ScanError> {
        ScanError::check_non_spatial(self.inputs)?;
        let ctx = self.context().with_feature(feature);
        Ok(self.worker.evaluate(&ctx, out))
    }

    /// Like [Self::evaluate_many], returning the number of rows copied from an earlier feature.
    pub fn evaluate_many_counted(&mut self, features: &[Feature], out: &mut [bool]) -> Result<usize, ScanError> {
        ScanError::check_batch(self.inputs)?;
        let ctx = self.context();
        Ok(self.worker.evaluate_many(&ctx, features, out))
    }
}

#[cfg(feature = "internal-testing")]
#[doc(hidden)]
impl FilterPlan {
    /// Like [Self::evaluate], returning the number of decisions made without evaluating a filter.
    pub fn evaluate_counted(&self, ctx: &EvalContext, out: &mut [bool]) -> Result<usize, ScanError> {
        ScanError::check_non_spatial(self.inputs)?;
        let ctx = at_filter_zoom(ctx);
        Ok(self.at(ctx.environment.globals.zoom).evaluate_local(&ctx, out, None, None))
    }

    /// Like [Self::evaluate_many], returning the number of rows copied from an earlier feature.
    pub fn evaluate_many_counted(
        &self,
        ctx: &EvalContext,
        features: &[Feature],
        out: &mut [bool],
    ) -> Result<usize, ScanError> {
        ScanError::check_batch(self.inputs)?;
        let ctx = at_filter_zoom(ctx);
        Ok(self.worker(ctx.environment.globals.zoom).evaluate_many(&ctx, features, out))
    }
}

pub(crate) struct FilterWorker {
    plan: Arc<Interval>,
    cache: ScanCache,
    many: Option<Box<many::Scratch>>,
}

#[derive(Default)]
struct ScanCache {
    batches: Vec<BoundDictionary>,
    individual: Vec<BoundDictionary>,
}

impl ScanCache {
    fn slot(slots: &mut Vec<BoundDictionary>, i: usize) -> &mut BoundDictionary {
        if slots.len() <= i {
            slots.resize_with(i + 1, BoundDictionary::default);
        }
        &mut slots[i]
    }
}

impl FilterWorker {
    fn shared(plan: Arc<Interval>) -> Self {
        Self { plan, cache: ScanCache::default(), many: None }
    }

    #[cfg(test)]
    pub(crate) fn filter_plan(&self) -> &Interval {
        &self.plan
    }

    /// Equivalent to [`FilterPlan::evaluate`] with worker-local MVT caches.
    pub fn evaluate(&mut self, ctx: &EvalContext, out: &mut [bool]) -> usize {
        self.with_host(ctx, out, None)
    }
    pub(crate) fn with_host(
        &mut self,
        ctx: &EvalContext,
        out: &mut [bool],
        host: Option<&crate::spatial::SpatialRow>,
    ) -> usize {
        self.plan.evaluate_local(ctx, out, Some(&mut self.cache), host)
    }
}

impl FilterPlan {
    /// Retain the expressions in input order. Scans share up to four zoom intervals.
    pub fn new(filters: &[Arc<Expression>]) -> Self {
        Self::from_vec(filters.to_vec())
    }

    pub(crate) fn from_vec(filters: Vec<Arc<Expression>>) -> Self {
        let inputs = filters.iter().fold(Dependencies::default(), |d, e| d | e.dependencies());
        Self { filters, inputs, intervals: Default::default(), static_bounds: crate::sync::OnceLock::new() }
    }

    #[cfg(test)]
    pub(crate) fn cached_count(&self) -> usize {
        crate::sync::try_lock(&self.intervals).unwrap().len()
    }

    // Bound retained plans and never hold the lock while compiling or evaluating.
    pub(crate) fn at(&self, zoom: f64) -> Arc<Interval> {
        const CAPACITY: usize = 4;
        let promote = |plans: &mut Vec<Arc<Interval>>| {
            let i = plans.iter().rposition(|plan| plan.zoom_range().contains(&zoom))?;
            let plan = plans.remove(i);
            plans.push(plan.clone());
            Some(plan)
        };
        // A missed lookup can recompile an entire group. Native workers can
        // wait for the short cache operation. Never spin or block on the web.
        let lookup = || {
            let plans = crate::sync::try_lock(&self.intervals);
            #[cfg(all(feature = "std", not(target_family = "wasm")))]
            let plans = plans.or_else(|| self.intervals.lock().ok());
            plans
        };
        if zoom.is_finite()
            && let Some(mut plans) = lookup()
            && let Some(plan) = promote(&mut plans)
        {
            return plan;
        }

        let static_bounds = self.static_bounds.get_or_init(|| {
            self.filters
                .iter()
                .map(|f| {
                    (!f.dependencies().intersects(Dependencies::ZOOM | Dependencies::HOST_CALLBACKS))
                        .then(|| f.filter_constraints(f64::NEG_INFINITY..f64::INFINITY))
                })
                .collect()
        });
        let plan = Arc::new(Interval::compile(&self.filters, zoom, static_bounds));
        if !plan.zoom_range().is_empty()
            && let Some(mut plans) = crate::sync::try_lock(&self.intervals)
        {
            if let Some(existing) = promote(&mut plans) {
                return existing;
            }
            let evicted = (plans.len() == CAPACITY).then(|| plans.remove(0));
            plans.push(plan.clone());
            drop(plans);
            drop(evicted);
        }
        plan
    }

    /// Union of inputs read by all filters before zoom specialization.
    /// Use this to select the appropriate evaluation method before scanning.
    pub fn dependencies(&self) -> Dependencies {
        self.inputs
    }

    /// Number of booleans per feature for [Self::evaluate] and [Self::evaluate_many].
    pub fn filter_count(&self) -> usize {
        self.filters.len()
    }

    /// Bind a worker to the environment’s filter zoom, or its display zoom if unset.
    pub fn scan<'a>(&'a self, env: &Environment<'a>) -> FilterScan<'a> {
        let mut environment = env.clone();
        environment.globals.zoom = env.filter_zoom.unwrap_or(env.globals.zoom);
        FilterScan { inputs: self.inputs, worker: self.worker(environment.globals.zoom), environment }
    }

    pub(crate) fn worker(&self, zoom: f64) -> FilterWorker {
        FilterWorker::shared(self.at(zoom))
    }

    /// Evaluate a spatial row at the filter zoom, preserving the supplied feature state.
    /// State-dependent filters require explicit feature state in the context, even if empty.
    /// The output must hold one boolean per filter.
    pub fn evaluate_spatial(
        &self,
        ctx: &EvalContext,
        row: &crate::spatial::SpatialRow,
        out: &mut [bool],
    ) -> Result<(), ScanError> {
        ScanError::check_spatial_state(self.inputs, ctx.feature_state())?;
        let ctx = at_filter_zoom(ctx);
        self.at(ctx.environment.globals.zoom).evaluate_local(&ctx, out, None, Some(row));
        Ok(())
    }

    /// Evaluate once at the environment's filter zoom ([Environment::with_filter_zoom]),
    /// or its display zoom if unset, as [Self::scan] does. Reuse a scan for repeated calls.
    ///
    /// # Panics
    /// Panics unless the output has one entry per filter.
    pub fn evaluate(&self, ctx: &EvalContext, out: &mut [bool]) -> Result<(), ScanError> {
        ScanError::check_non_spatial(self.inputs)?;
        let ctx = at_filter_zoom(ctx);
        self.at(ctx.environment.globals.zoom).evaluate_local(&ctx, out, None, None);
        Ok(())
    }
}

impl Interval {
    fn filter_count(&self) -> usize {
        self.filters.len()
    }

    /// Specialize zoom steps, rule out impossible filters, and group filters
    /// that require different values of one property. Other filters run for
    /// every feature. No sorting or eligibility checks are needed by callers.
    fn compile(filters: &[Arc<Expression>], zoom: f64, static_bounds: &[Option<FilterConstraints>]) -> Self {
        let mut plan = Self {
            filters: filters.to_vec(),
            zooms: f64::NEG_INFINITY..f64::INFINITY,
            common: Group::default(),
            dispatch: None,
            batch_inputs: crate::sync::OnceLock::new(),
        };
        if !zoom.is_finite() || enabled() & FILTERS == 0 {
            plan.zooms = 0.0..0.0;
            return plan;
        }
        for f in filters {
            if f.dependencies().contains(Dependencies::ZOOM) {
                restrict_zooms(&f.expr, zoom, &mut plan.zooms);
            }
        }
        // Pruning and dispatch must be valid for every zoom that can hit this entry.
        let domain = plan.zooms.clone();
        let bounds: Vec<BoundRef<'_>> = filters
            .iter()
            .enumerate()
            .map(|(i, f)| {
                if let Some(cached) = static_bounds.get(i).and_then(Option::as_ref) {
                    return BoundRef::Borrowed(cached);
                }
                // Host callbacks can change between calls. Keep these filters in
                // input order, even if a later condition proves they cannot match.
                if f.dependencies().intersects(Dependencies::HOST_CALLBACKS) {
                    BoundRef::Owned(FilterConstraints::unrestricted(&domain))
                } else {
                    BoundRef::Owned(f.filter_constraints(domain.clone()))
                }
            })
            .collect();

        let mut common: Vec<_> = bounds.iter().map(|c| !c.is_impossible()).collect();
        if let Some((key, mut groups)) = dispatch(&bounds, filters) {
            let mut moved = Vec::new();
            for g in groups.values_mut() {
                for &i in &g.indices {
                    common[i] = false;
                }
                // Compile a second dispatch level for large groups that partition
                // cleanly on another key (e.g. `class` x `subclass` / `brunnel`).
                if g.indices.len() >= 16
                    && let Some((sub_key, mut sub_groups)) = dispatch_subset(&g.indices, &bounds, filters, Some(&key))
                {
                    if moved.is_empty() {
                        moved.resize(filters.len(), false);
                    }
                    for sg in sub_groups.values_mut() {
                        for &i in &sg.indices {
                            moved[i] = true;
                        }
                        sg.compile(filters, zoom, &|i| {
                            matches!(bounds[i].property_values(&key), Some([_]))
                                && matches!(bounds[i].property_values(&sub_key), Some([_]))
                        });
                    }
                    g.indices.retain(|&i| !moved[i]);
                    for sg in sub_groups.values() {
                        for &i in &sg.indices {
                            moved[i] = false;
                        }
                    }
                    g.sub =
                        Some(Box::new((sub_key, sub_groups.into_iter().map(|(k, sg)| (k, Arc::new(sg))).collect())));
                }
                // Compile each filter at most once. Shared candidates keep
                // their original expressions and run only for matching values.
                g.compile(filters, zoom, &|i| matches!(bounds[i].property_values(&key), Some([_])));
            }
            plan.dispatch = Some((key, groups.into_iter().map(|(k, g)| (k, Arc::new(g))).collect()));
        }
        plan.common.indices.extend((0..filters.len()).filter(|&i| common[i]));
        plan.common.compile(filters, zoom, &|_| true);
        plan
    }

    /// Half-open range of finite filter zooms that can reuse this plan.
    pub fn zoom_range(&self) -> Range<f64> {
        self.zooms.clone()
    }

    fn evaluate_local(
        &self,
        ctx: &EvalContext,
        out: &mut [bool],
        mut cache: Option<&mut ScanCache>,
        host: Option<&crate::spatial::SpatialRow>,
    ) -> usize {
        assert_eq!(out.len(), self.filters.len());
        let z = ctx.environment.globals.zoom;
        let Some(properties) = ctx.properties().filter(|_| z.is_finite() && self.zooms.contains(&z)) else {
            for (i, (f, dst)) in self.filters.iter().zip(out).enumerate() {
                *dst = matches!(
                    eval_filter(f, ctx, host, cache.as_deref_mut().map(|c| ScanCache::slot(&mut c.individual, i))),
                    Value::Bool(true)
                );
            }
            return 0;
        };
        if self.common.indices.len() != out.len() {
            out.fill(false);
        }
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.before_dispatch += self.filters.len());
        let mut individual = self.common.run(&self.filters, ctx, properties, out, cache.as_deref_mut(), host);
        if let Some((key, groups)) = &self.dispatch
            && let Some(value) = properties.get(key).unwrap_or(crate::PropertyRef::Null).equality_key()
            && let Some(group) = groups.get(&value)
        {
            individual += group.run(&self.filters, ctx, properties, out, cache, host);
        }
        out.len() - individual
    }
}

fn eval_filter(
    expr: &Expression,
    ctx: &EvalContext,
    host: Option<&crate::spatial::SpatialRow>,
    dict: Option<&mut BoundDictionary>,
) -> Value {
    if let Some(h) = host
        && expr.needs_geometry()
    {
        expr.evaluate_spatial(ctx, h)
    } else {
        expr.evaluate_local(ctx, dict)
    }
}
impl Group {
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn compile(&mut self, filters: &[Arc<Expression>], zoom: f64, unique: &dyn Fn(usize) -> bool) {
        let eligible = |i: &usize| {
            unique(*i)
                && !filters[*i].dependencies().intersects(Dependencies::HOST_CALLBACKS)
                && FilterBatch::can_specialize(&filters[*i])
        };
        // Stable partition with one eligibility check per filter. Only the
        // candidates may be reordered, as the tail can invoke host callbacks.
        let mut tail = Vec::new();
        self.indices.retain(|i| {
            if eligible(i) {
                true
            } else {
                tail.push(*i);
                false
            }
        });
        let n = self.indices.len();
        self.indices.append(&mut tail);
        let candidates = &mut self.indices[..n];
        // Put filters with similar input reads in the same mask so lowering can
        // share slots and factor common tests. Only reorder batch candidates:
        // the tail includes observable image callbacks and must stay in order.
        if n > super::MAX_FILTERS {
            candidates.sort_by_cached_key(|&i| filters[i].filter_inputs().map(|inputs| inputs.properties));
        }
        let selected: Vec<_> = candidates.iter().map(|&i| filters[i].as_ref()).collect();
        self.batches = FilterBatch::compile_batches(&selected, Some(zoom));
    }

    fn run(
        &self,
        filters: &[Arc<Expression>],
        ctx: &EvalContext,
        properties: &Properties,
        out: &mut [bool],
        mut cache: Option<&mut ScanCache>,
        host: Option<&crate::spatial::SpatialRow>,
    ) -> usize {
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.candidates += self.indices.len());
        let mut individual = self.indices.len();
        let mut next = 0;
        for (range, batch) in &self.batches {
            // Only filters unique to this group can enter a batch. Its first
            // filter therefore identifies the batch across the whole plan.
            let local = cache.as_deref_mut().map(|c| ScanCache::slot(&mut c.batches, self.indices[range.start]));
            let mask = batch.run(
                ctx.environment.globals.zoom,
                ctx.geometry_type().map(GeometryType::as_str),
                properties,
                local,
            );
            if mask.0 == super::FALLBACK {
                continue;
            }
            for &i in &self.indices[next..range.start] {
                out[i] = matches!(
                    eval_filter(
                        &filters[i],
                        ctx,
                        host,
                        cache.as_deref_mut().map(|c| ScanCache::slot(&mut c.individual, i))
                    ),
                    Value::Bool(true)
                );
            }
            for (slot, &i) in batch.slots().zip(&self.indices[range.clone()]) {
                out[i] = mask.0 & slot.0 != 0;
            }
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|p| {
                p.fused += range.len();
                p.batches += 1;
            });
            individual -= range.len();
            next = range.end;
        }
        for &i in &self.indices[next..] {
            out[i] = matches!(
                eval_filter(
                    &filters[i],
                    ctx,
                    host,
                    cache.as_deref_mut().map(|c| ScanCache::slot(&mut c.individual, i))
                ),
                Value::Bool(true)
            );
        }
        if let Some((sub_key, sub_groups)) = self.sub.as_deref()
            && let Some(value) = properties.get(sub_key).unwrap_or(crate::PropertyRef::Null).equality_key()
            && let Some(sub_group) = sub_groups.get(&value)
        {
            individual += sub_group.run(filters, ctx, properties, out, cache, host);
        }
        individual
    }
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Reader, Result, Wire, Writer};
    // Runtime intervals depend on the evaluation history, not the input style.
    impl Wire for FilterPlan {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.filters)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            Ok(Self::from_vec(r.get()?))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Environment, EvalContext, Feature, Properties, PropertyRef, Value, compile_filter};
    use serde_json::json;

    #[test]
    fn depth_two_dispatch_builds_and_evaluates_subgroups() {
        // Three `class` buckets of 16 filters each (`road`, `water`, `land`)
        // make `class` win depth-1 dispatch (worst-case 16 vs 36 for `subclass`),
        // and inside `road` (16 filters) `subclass` wins depth-2 dispatch.
        let mut filters = Vec::new();
        for i in 0..16 {
            let sub = format!("sub_{}", i % 4);
            let expr = compile_filter(
                &json!([
                    "all",
                    ["==", ["get", "class"], "road"],
                    ["==", ["get", "subclass"], sub],
                    [">=", ["get", "rank"], i]
                ]),
                None,
            )
            .unwrap();
            filters.push(Arc::new(expr));
        }
        for (cls, attr) in [("water", "waterway"), ("land", "kind")] {
            for i in 0..16 {
                let val = format!("{cls}_{}", i % 4);
                let expr = compile_filter(
                    &json!([
                        "all",
                        ["==", ["get", "class"], cls],
                        ["==", ["get", attr], val],
                        [">=", ["get", "rank"], i]
                    ]),
                    None,
                )
                .unwrap();
                filters.push(Arc::new(expr));
            }
        }

        let plan = FilterPlan::from_vec(filters.clone());
        let env = Environment::at_zoom(14.0);
        let scan = plan.scan(&env);
        let (key, groups) = scan.worker.filter_plan().dispatch.as_ref().expect("expected depth-1 dispatch");
        assert_eq!(key, "class");
        let road_key = PropertyRef::String(crate::PropertyString::Borrowed("road")).equality_key().unwrap();
        let road = groups.get(&road_key).expect("expected road group");
        let (sub_key, sub_groups) = road.sub.as_deref().expect("expected depth-2 dispatch on road group");
        assert_eq!(sub_key, "subclass");
        assert_eq!(sub_groups.len(), 4);
        assert!(road.indices.is_empty());

        let probes = [
            json!({"class": "road", "subclass": "sub_0", "rank": 12}),
            json!({"class": "road", "subclass": "sub_3", "rank": 7}),
            json!({"class": "road", "subclass": "unknown", "rank": 100}),
            json!({"class": "road", "rank": 100}),
            json!({"class": "water", "waterway": "water_2", "rank": 10}),
            json!({"class": "land", "kind": "land_1", "rank": 5}),
            json!({"class": "park", "subclass": "sub_0", "rank": 100}),
        ];
        for raw in probes {
            let Value::Object(values) = Value::from_json(&raw) else { unreachable!() };
            let feature = Feature::new(Properties::Object(values));
            let ctx = EvalContext::at_zoom(14.0).with_feature(&feature);
            let mut got = vec![false; filters.len()];
            plan.evaluate(&ctx, &mut got).unwrap();
            let expected: Vec<bool> = filters.iter().map(|f| matches!(f.evaluate(&ctx), Value::Bool(true))).collect();
            assert_eq!(got, expected, "mismatch for probe {raw}");
        }
    }
}
