//! Prepare property programs and reuse per-feature, dictionary and camera results.
use super::ScanError;
use crate::style::{Layer, Layout, Paint};
use crate::{
    Dependencies as D, Environment, EvalContext, Feature, PreparedBindings, PreparedExpression, Properties,
    PropertyKeys, PropertyValue, TagTable, Type, Value, expr::ScanInput, hash::HashMap,
};
use alloc::{
    string::String,
    sync::{Arc, Weak},
    vec::Vec,
};

#[cfg(feature = "internal-testing")]
pub(crate) mod columns;
#[cfg(test)]
mod tests;

/// A requested output. Use an array of these to mix layout and paint keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Property {
    /// A layout property.
    Layout(Layout),
    /// A paint property.
    Paint(Paint),
}
impl From<Paint> for Property {
    fn from(k: Paint) -> Self {
        Self::Paint(k)
    }
}
impl From<Layout> for Property {
    fn from(k: Layout) -> Self {
        Self::Layout(k)
    }
}

impl Property {
    pub(super) fn get(self, layer: &Layer) -> Option<&PropertyValue> {
        match self {
            Self::Paint(k) => layer.data.paint.get(k),
            Self::Layout(k) => layer.data.layout.get(k),
        }
    }
}

#[derive(Clone, Copy)]
enum Memo {
    None,
    Camera,
    Tag(usize),
}

#[derive(Clone, Copy)]
enum Output {
    Direct(usize),
    Expression(usize),
}

struct Program {
    expr: Arc<crate::Expression>,
    memo: Memo,
    // Only repeated scalar outputs need storage across rows of a feature.
    shared: Option<usize>,
}

impl Program {
    #[inline]
    fn value(
        &self,
        prepared: &PreparedExpression<'_>,
        state: &mut State,
        ctx: &EvalContext<'_>,
        bound: bool,
        tags: &[Option<u32>],
    ) -> Value {
        let eval =
            |state: &mut State| prepared.evaluate_with_defaults(ctx, Some(&mut state.bindings), Some(&mut state.color));
        match self.memo {
            Memo::Camera => state
                .camera
                .get_or_insert_with(|| prepared.evaluate_with_defaults(ctx, Some(&mut state.bindings), None))
                .clone(),
            Memo::Tag(slot) if bound => {
                let key = tags[slot];
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|p| p.tag_lookups += 1);
                if let Some(value) = state.dictionary.get(&key) {
                    #[cfg(feature = "internal-filter-profile")]
                    crate::filter_profile::update(|p| p.tag_hits += 1);
                    value.clone()
                } else {
                    let value = eval(state);
                    if state.dictionary.len() < 64 {
                        state.dictionary.insert(key, value.clone());
                    }
                    value
                }
            }
            _ => eval(state),
        }
    }
}

/// An ordered selection of properties, possibly drawn from multiple layers.
/// The plan owns the selection and shares compiled expressions with the source
/// properties. It can outlive the document. Shared scalar programs run once per feature.
pub struct PropertyPlan {
    direct: Vec<PropertyValue>,
    programs: Vec<Program>,
    outputs: Vec<Output>,
    shared_count: usize,
    keys: HashMap<String, usize>,
    inputs: D,
    reuse_rows: bool,
}

impl Layer {
    /// Prepare a reusable plan for the requested properties in caller order.
    ///
    /// Fails on the first key this layer cannot provide, for example a property of another
    /// layer type or an incomplete custom reference. Call [`Self::property_plan`] to evaluate
    /// such keys to [`Value::Null`] instead.
    pub fn try_property_plan<K: Into<Property>>(
        &self,
        keys: impl IntoIterator<Item = K>,
    ) -> Result<PropertyPlan, super::LayerPlanError> {
        let props = keys
            .into_iter()
            .map(|k| {
                let key = k.into();
                key.get(self).ok_or_else(|| super::LayerPlanError {
                    kind: super::LayerPlanErrorKind::Unavailable,
                    layer_index: 0,
                    layer_id: self.id().into(),
                    property: key,
                })
            })
            .collect::<Result<Vec<_>, _>>()?;
        Ok(PropertyPlan::new(props))
    }

    /// Prepare a reusable plan for the requested properties in caller order.
    ///
    /// Unlike [`Self::try_property_plan`], unavailable keys evaluate to [`Value::Null`],
    /// so callers do not need a separate scalar fallback path.
    pub fn property_plan<K: Into<Property>>(&self, keys: impl IntoIterator<Item = K>) -> PropertyPlan {
        let missing = PropertyValue::from(Value::Null);
        let props: Vec<&PropertyValue> = keys.into_iter().map(|k| k.into().get(self).unwrap_or(&missing)).collect();
        PropertyPlan::new(props)
    }
}

impl core::fmt::Debug for PropertyPlan {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PropertyPlan").field("outputs", &self.output_count()).finish_non_exhaustive()
    }
}

impl PropertyPlan {
    pub(super) fn group_inputs(&self) -> impl Iterator<Item = (D, PropertyKeys)> {
        let expressions = self.programs.iter().map(|p| (p.expr.dependencies(), p.expr.property_keys()));
        let direct = self.direct.iter().filter(|p| p.as_literal().is_none());
        expressions.chain(direct.map(|p| (p.dependencies(), p.property_keys())))
    }

    pub(super) fn matches_output(&self, index: usize, value: &PropertyValue) -> bool {
        use crate::property::PropertyRepr::*;
        match self.outputs[index] {
            Output::Expression(i) => matches!(&value.0, Expr(e) if Arc::ptr_eq(e, &self.programs[i].expr)),
            Output::Direct(i) => match (&self.direct[i].0, &value.0) {
                (Function(a), Function(b)) => Arc::ptr_eq(a, b),
                (Constant(a), Constant(b)) => match (a, b) {
                    (Value::Number(a), Value::Number(b)) => a.to_bits() == b.to_bits(),
                    (Value::Color(a), Value::Color(b)) => {
                        a == b
                            && a.premultiplied_rgba().map(f64::to_bits) == b.premultiplied_rgba().map(f64::to_bits)
                            && a.rgba().map(f64::to_bits) == b.rgba().map(f64::to_bits)
                    }
                    (Value::Padding(a), Value::Padding(b)) => a.map(f64::to_bits) == b.map(f64::to_bits),
                    (Value::Formatted(a), Value::Formatted(b)) => Arc::ptr_eq(a, b),
                    (Value::NumberArray(a), Value::NumberArray(b)) => Arc::ptr_eq(a, b),
                    (Value::ColorArray(a), Value::ColorArray(b)) => Arc::ptr_eq(a, b),
                    (Value::VariableAnchorOffsetCollection(a), Value::VariableAnchorOffsetCollection(b)) => {
                        Arc::ptr_eq(a, b)
                    }
                    (Value::ResolvedImage(a), Value::ResolvedImage(b)) => Arc::ptr_eq(a, b),
                    (Value::ProjectionDefinition(a), Value::ProjectionDefinition(b)) => Arc::ptr_eq(a, b),
                    (Value::Collator(a), Value::Collator(b)) => Arc::ptr_eq(a, b),
                    _ => a.strict_eq(b),
                },
                _ => false,
            },
        }
    }

    /// Compile a selection from properties that will share one evaluation context.
    pub fn new<'a>(properties: impl IntoIterator<Item = &'a PropertyValue>) -> Self {
        let mut plan = Self::build(properties);
        plan.reuse_rows = plan.enable_row_reuse();
        plan
    }

    pub(super) fn build<'a>(properties: impl IntoIterator<Item = &'a PropertyValue>) -> Self {
        let mut shared = HashMap::default();
        let mut keys = HashMap::default();
        let mut direct = Vec::new();
        let mut programs: Vec<Program> = Vec::new();
        let mut shared_count = 0;
        let mut outputs = Vec::new();
        let mut inputs = D::default();
        for p in properties {
            inputs = inputs | p.dependencies();
            let crate::property::PropertyRepr::Expr(expr) = &p.0 else {
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|prof| *prof.property_memo.entry("direct").or_default() += 1);
                outputs.push(Output::Direct(direct.len()));
                direct.push(p.clone());
                continue;
            };
            let mut memo = Memo::None;
            // Array and object identity can be observable. Host callbacks must
            // run for every evaluation, even when the program is shared.
            if matches!(expr.expr.ty, Type::Number | Type::Boolean | Type::String | Type::Color | Type::Formatted)
                && !expr.dependencies().intersects(D::HOST_CALLBACKS)
            {
                let next = programs.len();
                let index = *shared.entry(Arc::as_ptr(expr)).or_insert(next);
                if index != next {
                    if programs[index].shared.is_none() {
                        programs[index].shared = Some(shared_count);
                        shared_count += 1;
                    }
                    #[cfg(feature = "internal-filter-profile")]
                    crate::filter_profile::update(|prof| *prof.property_memo.entry("shared").or_default() += 1);
                    outputs.push(Output::Expression(index));
                    continue;
                }
                let deps = expr.dependencies();
                if (D::ZOOM | D::GLOBAL_STATE).contains(deps) {
                    memo = Memo::Camera;
                } else if (D::FEATURE_PROPERTIES | D::ZOOM | D::GLOBAL_STATE).contains(deps)
                    && let PropertyKeys::Known(names) = p.property_keys()
                    && names.len() == 1
                {
                    let slot = keys.len();
                    memo = Memo::Tag(*keys.entry(names.into_iter().next().unwrap()).or_insert(slot));
                }
            }
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|prof| {
                let kind = match memo {
                    Memo::None => "none",
                    Memo::Camera => "camera",
                    Memo::Tag(_) => "tag",
                };
                *prof.property_memo.entry(kind).or_default() += 1;
            });
            outputs.push(Output::Expression(programs.len()));
            programs.push(Program { expr: expr.clone(), memo, shared: None });
        }
        Self { direct, programs, outputs, keys, shared_count, inputs, reuse_rows: false }
    }

    // Only cache complete scalar rows with a small, statically known input set.
    // Single-key expressions already have a per-expression dictionary cache.
    fn enable_row_reuse(&mut self) -> bool {
        let reject = |_reason: &'static str| {
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|prof| *prof.row_cache_disabled.entry(_reason).or_default() += 1);
            false
        };
        if self.keys.len() > ROW_KEYS {
            return reject("too_many_keys");
        }
        if self.outputs.len() > 8 {
            return reject("too_many_outputs");
        }
        if self.programs.len() < 2 && !self.programs.iter().any(|p| p.expr.expr.ty == Type::Formatted) {
            return reject("single_program");
        }
        if !self.programs.iter().any(|p| matches!(p.memo, Memo::None)) {
            return reject("all_memoized");
        }
        if self.direct.iter().any(|p| p.as_literal().is_none()) {
            return reject("non_literal_direct");
        }
        let mut extra = Vec::new();
        for p in &self.programs {
            if !matches!(p.expr.expr.ty, Type::Number | Type::Boolean | Type::String | Type::Color | Type::Formatted) {
                return reject("unsupported_type");
            }
            if !(D::FEATURE_PROPERTIES | D::ZOOM | D::GLOBAL_STATE).contains(p.expr.dependencies()) {
                return reject("unsupported_dependency");
            }
            if !matches!(p.memo, Memo::None) {
                continue;
            }
            let PropertyKeys::Known(names) = p.expr.property_keys() else {
                return reject("unknown_keys");
            };
            for name in names {
                if !self.keys.contains_key(&name) && !extra.contains(&name) {
                    extra.push(name);
                    if self.keys.len() + extra.len() > ROW_KEYS {
                        return reject("too_many_keys");
                    }
                }
            }
        }
        for name in extra {
            self.keys.insert(name, self.keys.len());
        }
        if self.keys.is_empty() {
            return reject("no_keys");
        }
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|prof| prof.row_cache_enabled += 1);
        true
    }

    /// Number of values returned per feature, including repeated selections.
    pub fn output_count(&self) -> usize {
        self.outputs.len()
    }

    /// Union of evaluation inputs read by the selected properties.
    /// Callers can check `plan.dependencies().contains(Dependencies::FEATURE_STATE)`
    /// to skip per-feature state lookups when no selected property reads feature state.
    pub fn dependencies(&self) -> D {
        self.inputs
    }

    /// Bind display zoom, global state and images for this scan.
    pub fn scan<'a>(&'a self, env: &Environment<'a>) -> PropertyScan<'a> {
        PropertyScan {
            environment: env.clone(),
            cache: RowCache::default(),
            rows: self.scan_with_width(env.globals.zoom, self.outputs.len()),

            heatmap_density: None,
            elevation: None,
            line_progress: None,
            distance_from_camera: None,
            accumulated: None,
        }
    }

    pub(super) fn scan_with_width(&self, zoom: f64, width: usize) -> PropertyRows<'_> {
        #[cfg(feature = "internal-filter-profile")]
        if !self.outputs.is_empty() {
            crate::filter_profile::update(|p| {
                p.property_scans += 1;
                if D::ENVIRONMENT_INPUTS.contains(self.inputs) {
                    p.property_fixed_scans += 1;
                }
                p.property_zoom_prepares += self.programs.len();
            });
        }
        let programs = self.programs.iter().map(|p| p.expr.prepare_zoom(zoom)).collect();
        PropertyRows {
            plan: self,
            programs,
            states: (0..self.programs.len()).map(|_| State::default()).collect(),
            table: Weak::new(),
            slots: Vec::new(),
            tags: vec![None; self.keys.len()],
            output: Vec::with_capacity(width),
            shared: vec![None; self.shared_count],
            touched: Vec::new(),
        }
    }
}

#[derive(Default)]
struct State {
    bindings: PreparedBindings,
    camera: Option<Value>,
    // A bounded cache per single-attribute expression, keyed by MVT value ID.
    dictionary: HashMap<Option<u32>, Value>,
    // Exclusive Color allocation reclaimed from the previous row's output slot.
    color: Option<Arc<crate::color::Color>>,
}

// Line opacity, width and color can depend on seven distinct attributes together.
const ROW_KEYS: usize = 7;
const MAX_ROWS: usize = 64;
type RowKey = [u32; ROW_KEYS];

// Offsets index complete rows in one flat buffer. Each scan binds its own
// environment and may reuse a row only within the same tag dictionary.
#[derive(Default)]
struct RowCache {
    offsets: HashMap<RowKey, usize>,
    values: Vec<Value>,
    seen: u8,
    reused: bool,
}

impl RowCache {
    fn clear(&mut self) {
        self.offsets.clear();
        self.values.clear();
        self.seen = 0;
        self.reused = false;
    }

    fn key(&mut self, changed: bool, tags: &[Option<u32>]) -> Option<RowKey> {
        if changed {
            self.clear();
        }
        // Avoid allocations for very short scans and stop probing if the
        // first 16 cached rows had no repeats.
        if self.seen < 2 {
            self.seen += 1;
            return None;
        }
        if !self.reused && self.offsets.len() >= 16 {
            return None;
        }
        // bind checks the table size, leaving zero for a missing property.
        let mut key = [0; ROW_KEYS];
        for (slot, tag) in key.iter_mut().zip(tags) {
            *slot = tag.map_or(0, |v| v + 1);
        }
        Some(key)
    }
}

/// Reusable scratch space for a property selection.
pub struct PropertyScan<'a> {
    environment: Environment<'a>,
    rows: PropertyRows<'a>,
    cache: RowCache,

    /// Current heatmap sample.
    pub heatmap_density: Option<f64>,
    /// Current elevation sample.
    pub elevation: Option<f64>,
    /// Current position along a line gradient.
    pub line_progress: Option<f64>,
    /// Optional per-sample override for `distance-from-camera`.
    /// When `None`, falls back to the environment's `globals.distance_from_camera`.
    pub distance_from_camera: Option<f64>,
    /// Accumulator for the current cluster reduction.
    pub accumulated: Option<Value>,
}

impl PropertyScan<'_> {
    /// Return values in request order. Pass None for a featureless evaluation.
    /// Spatial plans return [ScanError::MissingEvaluator] before reading the row.
    pub fn evaluate<'f>(&mut self, feature: impl Into<Option<&'f Feature>>) -> Result<&[Value], ScanError> {
        self.evaluate_with_state(feature, None)
    }

    /// Evaluate one feature with its current state.
    pub fn evaluate_with_state<'f>(
        &mut self,
        feature: impl Into<Option<&'f Feature>>,
        state: impl Into<Option<&'f crate::Object>>,
    ) -> Result<&[Value], ScanError> {
        ScanError::check_non_spatial(self.rows.plan.inputs)?;
        Ok(self.evaluate_row(feature.into().map(ScanInput::Full), state.into(), None))
    }

    /// Evaluate one host row without copying geometry.
    /// Pass an explicit state, possibly empty, when this plan reads feature state.
    /// Otherwise the call fails with [ScanError::FeatureStateRequired] before evaluation.
    pub fn evaluate_spatial(
        &mut self,
        feature: &Feature,
        state: Option<&crate::Object>,
        row: &crate::spatial::SpatialRow,
    ) -> Result<&[Value], ScanError> {
        ScanError::check_spatial_state(self.rows.plan.inputs, state)?;
        Ok(self.evaluate_row(Some(ScanInput::Full(feature)), state, Some(row)))
    }
    fn evaluate_row(
        &mut self,
        input: Option<ScanInput<'_>>,
        state: Option<&crate::Object>,
        spatial: Option<&crate::spatial::SpatialRow>,
    ) -> &[Value] {
        let rows = &mut self.rows;
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.property_rows += 1);
        let previous = rows.table.as_ptr();
        let bound = rows.bind(input.map(ScanInput::properties));
        let cache = &mut self.cache;
        let mut insert = None;
        if bound
            && rows.plan.reuse_rows
            && let Some(key) = cache.key(previous != rows.table.as_ptr(), &rows.tags)
        {
            if let Some(&start) = cache.offsets.get(&key) {
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|p| p.property_hits += 1);
                cache.reused = true;
                return &cache.values[start..start + rows.plan.outputs.len()];
            }
            if cache.offsets.len() < MAX_ROWS {
                insert = Some(key);
            }
        }
        let mut ctx = EvalContext::from(&self.environment);
        if let Some(distance) = self.distance_from_camera {
            ctx.environment.globals.distance_from_camera = distance;
        }
        ctx.set_input(input);
        ctx.set_feature_state(state);

        ctx.heatmap_density = self.heatmap_density;
        ctx.elevation = self.elevation;
        ctx.line_progress = self.line_progress;
        ctx.accumulated = self.accumulated.clone();
        rows.row(&ctx, bound, 0..rows.plan.outputs.len(), spatial);
        if let Some(key) = insert {
            cache.offsets.insert(key, cache.values.len());
            cache.values.extend_from_slice(&rows.output);
        }
        &rows.output
    }
}

// Both owners bind one immutable environment for the lifetime of these rows.
pub(super) struct PropertyRows<'a> {
    plan: &'a PropertyPlan,
    programs: Vec<PreparedExpression<'a>>,
    states: Vec<State>,
    table: Weak<TagTable>,
    slots: Vec<Option<usize>>,
    tags: Vec<Option<u32>>,
    output: Vec<Value>,
    shared: Vec<Option<Value>>,
    touched: Vec<usize>,
}

impl PropertyRows<'_> {
    #[cfg(test)]
    pub(super) fn storage_counts(&self) -> (usize, usize, usize) {
        (self.states.len(), self.shared.len(), self.touched.len())
    }

    pub(super) fn bind(&mut self, properties: Option<&Properties>) -> bool {
        for i in self.touched.drain(..) {
            self.shared[i] = None;
        }
        if self.tags.is_empty() {
            return false;
        }
        let Some(Properties::Tags(crate::TagRange { table, start, end })) = properties else {
            return false;
        };
        let Some(pairs) = table.pairs(*start, *end) else { return false };
        if self.table.as_ptr() != Arc::as_ptr(table) {
            if table.keys.len() > 1024 || table.values.len() > u32::MAX as usize {
                return false;
            }
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|p| p.property_binds += 1);
            self.table = Arc::downgrade(table);
            self.slots.clear();
            if !table.bind_indexed(
                &mut self.slots,
                None,
                self.plan.keys.iter().map(|(k, &slot)| (k.as_str(), Some(slot))),
                self.plan.keys.len(),
            ) {
                self.slots.extend(table.keys.iter().map(|k| self.plan.keys.get(k.as_ref()).copied()));
            }
            for state in &mut self.states {
                state.dictionary.clear();
            }
        }
        self.tags.fill(None);
        table.visit_bound_pairs(pairs, &self.slots, |slot, v| self.tags[slot] = Some(v));
        true
    }

    // Non-finite zooms cannot use a prepared program or reuse a cached row.
    pub(super) fn unprepared(
        &mut self,
        ctx: &EvalContext,
        range: core::ops::Range<usize>,
        host: Option<&crate::spatial::SpatialRow>,
    ) -> &[Value] {
        self.output.clear();
        self.output.extend(self.plan.outputs[range].iter().map(|&output| match output {
            Output::Direct(id) => self.plan.direct[id].evaluate(ctx),
            Output::Expression(id) => {
                let e = &self.plan.programs[id].expr;
                match host {
                    Some(h) => e.evaluate_spatial(ctx, h),
                    None => e.evaluate(ctx),
                }
            }
        }));
        &self.output
    }

    pub(super) fn row(
        &mut self,
        ctx: &EvalContext,
        bound: bool,
        range: core::ops::Range<usize>,
        host: Option<&crate::spatial::SpatialRow>,
    ) -> &[Value] {
        self.output.resize_with(range.len(), || Value::Null);
        for (dst, &output) in self.output.iter_mut().zip(&self.plan.outputs[range]) {
            let i = match output {
                Output::Direct(id) => {
                    *dst = self.plan.direct[id].evaluate(ctx);
                    continue;
                }
                Output::Expression(i) => i,
            };
            let program = &self.plan.programs[i];
            if let Some(slot) = program.shared
                && let Some(v) = &self.shared[slot]
            {
                *dst = v.clone();
                continue;
            }
            if matches!(dst, Value::Formatted(_))
                && program.shared.is_none()
                && matches!(program.memo, Memo::None)
                && crate::compiler::refill_label(&program.expr, ctx, dst)
            {
                continue;
            }
            let state = &mut self.states[i];
            // Reclaim an unshared Color slot from the previous row before
            // overwriting it so continuous color ramps do not allocate per feature.
            if state.color.is_none()
                && let Value::Color(arc) = dst
                && Arc::get_mut(arc).is_some()
                && let Value::Color(old) = core::mem::replace(dst, Value::Null)
            {
                state.color = Some(old);
            }
            let value = if let Some(h) = host
                && program.expr.needs_geometry()
            {
                program.expr.evaluate_spatial(ctx, h)
            } else {
                program.value(&self.programs[i], state, ctx, bound, &self.tags)
            };
            if let Some(slot) = program.shared {
                self.touched.push(slot);
                self.shared[slot] = Some(value.clone());
            }
            *dst = value;
        }
        &self.output
    }
}
