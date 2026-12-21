//! Batch evaluation for caller-selected properties. The plan shares compiled
//! programs. A scan owns the bindings and result storage for one worker.
mod grouped;
pub(crate) mod matcher;
mod tiles;

use super::{Key, Layer, Layout, Paint};
use crate::{
    CanonicalTileId, Dependencies as D, Environment, EvalContext, Feature, FeatureParts, PreparedBindings,
    PreparedExpression, PropValue, Properties, PropertyKeys, TagTable, Type, Value, compiler::fused::FilterWorker,
    hash::HashMap, plan::FilterPlan,
};
use alloc::string::String;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

/// A requested output. Use an array of these to mix layout and paint keys.
#[derive(Clone, Copy, Debug)]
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
    fn get(self, layer: &Layer) -> Option<&PropValue> {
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

/// An ordered selection of properties, possibly drawn from multiple layers.
/// The plan owns the selection and shares compiled expressions with the source
/// properties. It can outlive the document. Shared scalar programs run once per feature.
pub struct PropertyPlan {
    direct: Vec<PropValue>,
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
    /// Returns `None` if any requested key is unavailable for this layer
    /// (for example a property from another layer type or an incomplete custom reference).
    /// Call [`Self::property_plan`] to always produce a plan, substituting `Value::Null`
    /// for unavailable keys.
    pub fn prepare_properties<K: Into<Property>>(&self, keys: impl IntoIterator<Item = K>) -> Option<PropertyPlan> {
        keys.into_iter().map(|k| k.into().get(self)).collect::<Option<Vec<_>>>().map(PropertyPlan::new)
    }

    /// Prepare a reusable plan for the requested properties in caller order.
    ///
    /// Unlike [`Self::prepare_properties`], unavailable keys evaluate to [`Value::Null`]
    /// instead of returning `None`, so callers do not need a separate scalar fallback path.
    pub fn property_plan<K: Into<Property>>(&self, keys: impl IntoIterator<Item = K>) -> PropertyPlan {
        let missing = PropValue::from(Value::Null);
        let props: Vec<&PropValue> = keys.into_iter().map(|k| k.into().get(self).unwrap_or(&missing)).collect();
        PropertyPlan::new(props)
    }
}

impl core::fmt::Debug for PropertyPlan {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("PropertyPlan").field("outputs", &self.output_count()).finish_non_exhaustive()
    }
}

impl PropertyPlan {
    fn matches_output(&self, output: Output, value: &PropValue) -> bool {
        use crate::property::PropertyRepr::*;
        match output {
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
    pub fn new<'a>(properties: impl IntoIterator<Item = &'a PropValue>) -> Self {
        let mut plan = Self::build(properties);
        plan.reuse_rows = plan.enable_row_reuse();
        plan
    }

    fn build<'a>(properties: impl IntoIterator<Item = &'a PropValue>) -> Self {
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
            outputs.push(Output::Expression(programs.len()));
            programs.push(Program { expr: expr.clone(), memo, shared: None });
        }
        Self { direct, programs, outputs, keys, shared_count, inputs, reuse_rows: false }
    }

    // Only cache complete scalar rows with a small, statically known input set.
    // Single-key expressions already have a per-expression dictionary cache.
    fn enable_row_reuse(&mut self) -> bool {
        if self.keys.len() > ROW_KEYS
            || self.outputs.len() > 8
            || (self.programs.len() < 2 && !self.programs.iter().any(|p| p.expr.expr.ty == Type::Formatted))
            || !self.programs.iter().any(|p| matches!(p.memo, Memo::None))
            || self.direct.iter().any(|p| p.as_literal().is_none())
        {
            return false;
        }
        let mut extra = Vec::new();
        for p in &self.programs {
            if !matches!(p.expr.expr.ty, Type::Number | Type::Boolean | Type::String | Type::Color | Type::Formatted)
                || !(D::FEATURE_PROPERTIES | D::ZOOM | D::GLOBAL_STATE).contains(p.expr.dependencies())
            {
                return false;
            }
            if !matches!(p.memo, Memo::None) {
                continue;
            }
            let PropertyKeys::Known(names) = p.expr.property_keys() else { return false };
            for name in names {
                if !self.keys.contains_key(&name) && !extra.contains(&name) {
                    extra.push(name);
                    if self.keys.len() + extra.len() > ROW_KEYS {
                        return false;
                    }
                }
            }
        }
        for name in extra {
            self.keys.insert(name, self.keys.len());
        }
        !self.keys.is_empty()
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
            tile: None,
            heatmap_density: None,
            elevation: None,
            line_progress: None,
            distance_from_camera: None,
            accumulated: None,
        }
    }

    fn scan_with_width(&self, zoom: f64, width: usize) -> PropertyRows<'_> {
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

const ROW_KEYS: usize = 6;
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
    fn key(&mut self, changed: bool, tags: &[Option<u32>]) -> Option<RowKey> {
        if changed {
            self.offsets.clear();
            self.values.clear();
            self.seen = 0;
            self.reused = false;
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
    tile: Option<CanonicalTileId>,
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
    /// Set or clear the fallback tile for features with unbound geometry.
    pub fn set_tile(&mut self, tile: impl Into<Option<CanonicalTileId>>) {
        self.tile = tile.into();
    }

    /// Return values in request order. Pass None for a featureless evaluation.
    pub fn evaluate<'f>(&mut self, feature: impl Into<Option<&'f Feature>>) -> &[Value] {
        self.evaluate_with_state(feature, None)
    }

    /// Evaluate one feature with its current state.
    pub fn evaluate_with_state<'f>(
        &mut self,
        feature: impl Into<Option<&'f Feature>>,
        state: impl Into<Option<&'f crate::Object>>,
    ) -> &[Value] {
        self.evaluate_row(feature.into(), None, state.into())
    }

    /// Evaluate a borrowed row without constructing a [`Feature`] or cloning its properties.
    /// Spatial expressions see no coordinates, just as for a feature without geometry.
    pub fn evaluate_parts(&mut self, parts: FeatureParts<'_>) -> &[Value] {
        self.evaluate_parts_with_state(parts, None)
    }

    /// Like [`Self::evaluate_parts`], with the current feature's state.
    pub fn evaluate_parts_with_state<'f>(
        &mut self,
        parts: FeatureParts<'f>,
        state: impl Into<Option<&'f crate::Object>>,
    ) -> &[Value] {
        self.evaluate_row(None, Some(&parts), state.into())
    }

    fn evaluate_row(
        &mut self,
        feature: Option<&Feature>,
        parts: Option<&FeatureParts<'_>>,
        state: Option<&crate::Object>,
    ) -> &[Value] {
        let rows = &mut self.rows;
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.property_rows += 1);
        let previous = rows.table.as_ptr();
        let bound = rows.bind(feature.map(|f| &f.properties).or_else(|| parts.map(|p| p.properties)));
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
        ctx.set_feature(feature);
        ctx.parts = parts.copied();
        ctx.set_feature_state(state);
        ctx.canonical = self.tile;
        ctx.heatmap_density = self.heatmap_density;
        ctx.elevation = self.elevation;
        ctx.line_progress = self.line_progress;
        ctx.accumulated = self.accumulated.clone();
        rows.row(&ctx, bound, 0..rows.plan.outputs.len());
        if let Some(key) = insert {
            cache.offsets.insert(key, cache.values.len());
            cache.values.extend_from_slice(&rows.output);
        }
        &rows.output
    }
}

// Both owners bind one immutable environment for the lifetime of these rows.
struct PropertyRows<'a> {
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
    fn bind(&mut self, properties: Option<&Properties>) -> bool {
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
        for &[k, v] in pairs {
            if let Some(&Some(slot)) = self.slots.get(k as usize)
                && (v as usize) < table.values.len()
            {
                self.tags[slot] = Some(v);
            }
        }
        true
    }

    fn row(&mut self, ctx: &EvalContext, bound: bool, range: core::ops::Range<usize>) {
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
            let eval = |state: &mut State| {
                self.programs[i].evaluate_with_defaults(ctx, Some(&mut state.bindings), Some(&mut state.color))
            };
            let value = match program.memo {
                Memo::Camera => state
                    .camera
                    .get_or_insert_with(|| {
                        self.programs[i].evaluate_with_defaults(ctx, Some(&mut state.bindings), None)
                    })
                    .clone(),
                Memo::Tag(slot) if bound => {
                    let key = self.tags[slot];
                    if let Some(value) = state.dictionary.get(&key) {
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
            };
            if let Some(slot) = program.shared {
                self.touched.push(slot);
                self.shared[slot] = Some(value.clone());
            }
            *dst = value;
        }
    }
}

fn visit_hits(matches: &[bool], mut visit: impl FnMut(usize)) {
    // Each matching byte has exactly one bit set. Skip eight misses at once.
    let (chunks, tail) = matches.as_chunks::<8>();
    for (i, chunk) in chunks.iter().enumerate() {
        let mut bits = u64::from_le_bytes(chunk.map(u8::from));
        while bits != 0 {
            visit(i * 8 + bits.trailing_zeros() as usize / 8);
            bits &= bits - 1;
        }
    }
    for (i, &hit) in tail.iter().enumerate() {
        if hit {
            visit(chunks.len() * 8 + i);
        }
    }
}

// Small groups can test slots directly. For wide groups invert the mapping once:
// one filter may select several non-adjacent layers, interleaved with unfiltered ones.
enum LayerSelection {
    Direct(Vec<Option<usize>>),
    Indexed { always: Vec<u64>, starts: Vec<usize>, layers: Vec<usize> },
}

impl LayerSelection {
    fn new(slots: Vec<Option<usize>>, filters: usize) -> Self {
        if filters < 16 {
            return Self::Direct(slots);
        }
        let mut always = vec![0; slots.len().div_ceil(64)];
        let mut starts = vec![0; filters + 1];
        for (row, slot) in slots.iter().enumerate() {
            if let Some(i) = slot {
                starts[*i] += 1;
            } else {
                always[row / 64] |= 1 << (row % 64);
            }
        }
        // Turn counts into exclusive ends, then fill backwards to leave start offsets.
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut layers = vec![0; starts[filters]];
        for (row, slot) in slots.into_iter().enumerate() {
            if let Some(i) = slot {
                starts[i] -= 1;
                layers[starts[i]] = row;
            }
        }
        Self::Indexed { always, starts, layers }
    }

    fn visit(&self, matches: &[bool], accepted: &mut Vec<u64>, mut visit: impl FnMut(usize)) {
        let (always, starts, layers) = match self {
            Self::Indexed { always, starts, layers } => (always, starts, layers),
            Self::Direct(slots) => {
                for (row, &slot) in slots.iter().enumerate() {
                    if slot.is_none_or(|i| matches[i]) {
                        visit(row);
                    }
                }
                return;
            }
        };
        accepted.clone_from(always);
        let mark = |slot: usize| {
            for &row in &layers[starts[slot]..starts[slot + 1]] {
                accepted[row / 64] |= 1 << (row % 64);
            }
        };
        visit_hits(matches, mark);
        for (i, &word) in accepted.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                visit(i * 64 + bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
    }
}

/// Reason a layer cannot supply a requested output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerPlanErrorKind {
    /// The layer type does not provide this property.
    Unavailable,
    /// This property requires samples within a feature or a cluster reduction.
    SampleInput,
}

/// A requested output is unavailable on a layer in a [LayerPlan].
#[derive(Debug)]
#[non_exhaustive]
pub struct LayerPlanError {
    /// Why the output cannot be evaluated per feature.
    pub kind: LayerPlanErrorKind,
    /// Zero-based index in the input to the constructor.
    pub layer_index: usize,
    /// ID of the layer that lacks the property.
    pub layer_id: String,
    /// Requested paint or layout key.
    pub property: Property,
}

impl core::fmt::Display for LayerPlanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let name = match self.property {
            Property::Paint(key) => key.name(),
            Property::Layout(key) => key.name(),
        };
        write!(f, "layer {} ({:?}) ", self.layer_index, self.layer_id)?;
        match self.kind {
            LayerPlanErrorKind::Unavailable => write!(f, "does not support {name}"),
            LayerPlanErrorKind::SampleInput => write!(f, "requires sample inputs for {name}"),
        }
    }
}

impl core::error::Error for LayerPlanError {}

/// Missing inputs detected before a layer scan invokes the visitor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum LayerScanError {
    /// Bulk evaluation cannot supply state for individual features.
    FeatureStateRequired,
    /// The feature has no embedded tile ID and the scan has no fallback tile.
    MissingTile,
}

impl core::fmt::Display for LayerScanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::FeatureStateRequired => "feature state required, use evaluate_with_state",
            Self::MissingTile => "spatial evaluation requires a feature tile or set_tile",
        })
    }
}

impl core::error::Error for LayerScanError {}

/// A group of layers for the same feature stream. The caller selects source,
/// source-layer and display visibility. A group evaluates filters before paint.
/// The plan retains the selected programs and can outlive the source layers.
/// Keep the input order to associate each match with your own layer data.
pub struct LayerPlan {
    inputs: D,
    group_keys: Option<grouped::GroupKeys>,
    filters: FilterPlan,
    selection: LayerSelection,
    properties: PropertyPlan,
    keys: Vec<Property>,
    bindings: Vec<(String, Option<usize>)>,
}

impl LayerPlan {
    /// Select matching layers without evaluating any properties.
    /// Each match is visited in plan order with an empty value slice.
    pub fn filters_only<'a>(layers: impl IntoIterator<Item = &'a Layer>) -> Self {
        Self::new(layers, core::iter::empty::<Property>()).expect("no property keys to validate")
    }

    /// Number of input layers, including unfiltered layers and layers sharing a filter.
    pub fn layer_count(&self) -> usize {
        self.bindings.len()
    }

    /// Union of evaluation inputs read by all filters and selected properties in this plan.
    pub fn dependencies(&self) -> D {
        self.inputs
    }

    /// Select existing layers from a [`super::Style`], including incremental
    /// revisions. This shares their original programs without recompiling paint.
    ///
    /// # Errors
    /// Returns the first unavailable or sample-dependent property in layer order, then key order.
    pub fn new<'a, K: Into<Property>>(
        layers: impl IntoIterator<Item = &'a Layer>,
        keys: impl IntoIterator<Item = K>,
    ) -> Result<Self, LayerPlanError> {
        let keys = keys.into_iter().map(Into::into).collect::<Vec<_>>();
        let mut filters = Vec::new();
        let mut ids = HashMap::default();
        let mut slots = Vec::new();
        let mut bindings = Vec::new();
        let mut properties = Vec::new();
        let mut inputs = D::default();
        for (layer_index, layer) in layers.into_iter().enumerate() {
            if let Some(filter) = &layer.data.filter {
                inputs = inputs | filter.dependencies();
            }
            let slot = layer.data.filter.as_ref().map(|f| {
                // Each layer must observe its own host callbacks, even for a shared filter.
                if f.dependencies().intersects(D::HOST_CALLBACKS) {
                    filters.push(f.clone());
                    return filters.len() - 1;
                }
                *ids.entry(Arc::as_ptr(f)).or_insert_with(|| {
                    filters.push(f.clone());
                    filters.len() - 1
                })
            });
            slots.push(slot);
            bindings.push((layer.id().into(), slot));
            for &key in &keys {
                let unavailable = || LayerPlanError {
                    kind: LayerPlanErrorKind::Unavailable,
                    layer_index,
                    layer_id: layer.id().into(),
                    property: key,
                };
                let original = key.get(layer).ok_or_else(unavailable)?;
                let deps = original.dependencies();
                if deps.intersects(D::LINE_PROGRESS | D::HEATMAP_DENSITY | D::ELEVATION | D::ACCUMULATED) {
                    return Err(LayerPlanError { kind: LayerPlanErrorKind::SampleInput, ..unavailable() });
                }
                inputs = inputs | deps;
                properties.push(original);
            }
        }
        let properties = PropertyPlan::build(properties);
        Ok(Self {
            inputs,
            group_keys: grouped::GroupKeys::collect(slots.len(), &keys, &filters, &properties),
            selection: LayerSelection::new(slots, filters.len()),
            filters: FilterPlan::from_vec(filters),

            properties,
            keys,
            bindings,
        })
    }

    /// Can this plan still evaluate the same keys for these layers, in this order?
    /// Reapply source and visibility selection first. Changed layer IDs, filters or
    /// selected outputs require a rebuild. Unselected properties are ignored.
    /// Independently compiled programs can conservatively return false.
    pub fn is_compatible_with<'a>(&self, layers: impl IntoIterator<Item = &'a Layer>) -> bool {
        let mut layers = layers.into_iter();
        let mut outputs = self.properties.outputs.iter();
        for (id, slot) in &self.bindings {
            let Some(layer) = layers.next() else { return false };
            if layer.id() != id {
                return false;
            }
            match (slot, &layer.data.filter) {
                (None, None) => {}
                (Some(i), Some(filter)) if Arc::ptr_eq(&self.filters.filters[*i], filter) => {}
                _ => return false,
            }
            for &key in &self.keys {
                let Some(value) = key.get(layer) else { return false };
                if !self.properties.matches_output(*outputs.next().unwrap(), value) {
                    return false;
                }
            }
        }
        layers.next().is_none()
    }

    /// Bind a snapshot of the environment. Create a new scan for a new display zoom
    /// or global state. Each worker keeps its own buffers across tiles.
    /// Scans in the same zoom interval can share a filter plan. Cache eviction
    /// or concurrent construction can cause a rebuild without affecting live scans.
    /// [Environment::with_filter_zoom] overrides the display zoom for filters only.
    pub fn scan<'a>(&'a self, env: &Environment<'a>) -> LayerScan<'a> {
        let zoom = env.globals.zoom;
        let filter_zoom = env.filter_zoom.unwrap_or(zoom);
        LayerScan {
            environment: env.clone(),
            tile: None,
            plan: self,
            tiles: tiles::TileCache::new(DEFAULT_TILE_BUDGET),
            filter_zoom,
            filters: self.filters.worker(filter_zoom),
            matches: vec![false; self.filters.filter_count()],
            accepted: Vec::new(),
            properties: self.properties.scan_with_width(zoom, self.keys.len()),
        }
    }
}

const DEFAULT_TILE_BUDGET: usize = 256 * 1024;

/// One worker's filter and output buffers.
pub struct LayerScan<'a> {
    environment: Environment<'a>,
    tile: Option<CanonicalTileId>,
    plan: &'a LayerPlan,
    tiles: tiles::TileCache,
    filter_zoom: f64,
    filters: FilterWorker,
    matches: Vec<bool>,
    accepted: Vec<u64>,
    properties: PropertyRows<'a>,
}
impl LayerScan<'_> {
    /// Set the per-scan byte budget for line paint reused across calls to
    /// [Self::evaluate_many]. Defaults to 256 KiB. Zero disables cross-tile
    /// reuse without affecting reuse within a call.
    ///
    /// This clears previous entries. Storage grows on demand. The budget covers
    /// retained table, key and result allocations, excluding allocator overhead
    /// and temporary working memory.
    #[must_use]
    pub fn with_cache_budget(mut self, bytes: usize) -> Self {
        self.tiles = tiles::TileCache::new(bytes);
        self
    }

    /// Set or clear the fallback tile for features with unbound geometry.
    /// A tile carried by the feature takes precedence.
    pub fn set_tile(&mut self, tile: impl Into<Option<CanonicalTileId>>) {
        self.tile = tile.into();
    }

    fn check_tile(&self, feature: &Feature) -> Result<(), LayerScanError> {
        if self.plan.inputs.contains(D::GEOMETRY) && self.tile.is_none() && feature.geometry_tile().is_none() {
            return Err(LayerScanError::MissingTile);
        }
        Ok(())
    }

    /// Visit accepted layers in input order with no feature state.
    /// Each row contains values in the requested order.
    pub fn evaluate(&mut self, feature: &Feature, visit: impl FnMut(usize, &[Value])) -> Result<(), LayerScanError> {
        self.run(feature, None, visit)
    }

    /// Visit accepted layers with state supplied for this feature only.
    pub fn evaluate_with_state(
        &mut self,
        feature: &Feature,
        state: &crate::Object,
        visit: impl FnMut(usize, &[Value]),
    ) -> Result<(), LayerScanError> {
        self.run(feature, Some(state), visit)
    }

    fn run(
        &mut self,
        feature: &Feature,
        state: Option<&crate::Object>,
        visit: impl FnMut(usize, &[Value]),
    ) -> Result<(), LayerScanError> {
        self.check_tile(feature)?;
        let mut ctx = EvalContext::from(&self.environment).with_feature(feature);
        ctx.feature_state = state;
        ctx.canonical = self.tile;
        self.evaluate_context(&ctx, visit);
        Ok(())
    }

    fn evaluate_context(&mut self, ctx: &EvalContext, visit: impl FnMut(usize, &[Value])) {
        let filter_zoom = self.filter_zoom;
        self.matches.truncate(self.plan.filters.filter_count());
        if filter_zoom.to_bits() == ctx.environment.globals.zoom.to_bits() {
            self.filters.evaluate(ctx, &mut self.matches);
        } else {
            let mut tile = ctx.clone();
            tile.set_zoom(filter_zoom);
            self.filters.evaluate(&tile, &mut self.matches);
        }
        self.plan.visit(&mut self.properties, &mut self.accepted, &self.matches, ctx, filter_zoom, visit);
    }

    /// Visit matching layers in feature order, then plan order. The callback receives
    /// the feature index, layer index and values in requested property order.
    /// For filter-only plans and line paint, features may reuse matching layers and values when all
    /// relevant inputs agree. See [Self::with_cache_budget] for cross-tile reuse.
    ///
    /// # Errors
    /// Rejects plans that read feature state and spatial inputs missing a tile
    /// before emitting any rows. Use [Self::evaluate_with_state] for stateful paint.
    pub fn evaluate_many(
        &mut self,
        features: &[Feature],
        visit: impl FnMut(usize, usize, &[Value]),
    ) -> Result<(), LayerScanError> {
        if self.plan.inputs.contains(D::FEATURE_STATE) {
            return Err(LayerScanError::FeatureStateRequired);
        }
        if self.plan.inputs.contains(D::GEOMETRY) && self.tile.is_none() {
            for feature in features {
                self.check_tile(feature)?;
            }
        }
        let mut ctx = EvalContext::from(&self.environment);
        ctx.canonical = self.tile;
        self.evaluate_batch(ctx, features, visit);
        Ok(())
    }

    fn evaluate_batch<'a>(
        &mut self,
        mut local: EvalContext<'a>,
        features: &'a [Feature],
        mut visit: impl FnMut(usize, usize, &[Value]),
    ) {
        let filter_zoom = self.filter_zoom;
        let width = self.plan.filters.filter_count();
        // Preserve call order with the visitor when a filter or selected property can call the host.
        let env = &local.environment;
        if width == 0
            || (env.image_lookup.is_some() && self.plan.inputs.contains(D::AVAILABLE_IMAGES))
            || (env.supported_script.is_some() && self.plan.inputs.contains(D::SUPPORTED_SCRIPT))
        {
            for (i, feature) in features.iter().enumerate() {
                local.set_feature(feature);
                self.evaluate_context(&local, |layer, row| visit(i, layer, row));
            }
            return;
        }
        let mut offset = self.grouped_prefix(&mut local, features, &mut visit);
        if offset == features.len() {
            return;
        }
        // A row of misses still produces output if any layer is unfiltered.
        let filtered =
            matches!(&self.plan.selection, LayerSelection::Direct(slots) if slots.iter().all(Option::is_some));
        let mut tile = local.clone();
        tile.set_feature(None);
        tile.set_zoom(filter_zoom);
        let mut apply = |i: usize, matches: &[bool]| {
            local.set_feature(&features[i]);
            self.plan.visit(&mut self.properties, &mut self.accepted, matches, &local, filter_zoom, |layer, row| {
                visit(i, layer, row)
            });
        };
        if filtered && offset == 0 {
            offset = self.filters.visit_matching_prefix(&tile, features, &mut apply);
        }
        // Reuse the single-feature buffer. Bound the matrix to 32 KiB or one wider row.
        let rows = (32 * 1024 / width).max(1);
        for batch in features[offset..].chunks(rows) {
            self.matches.resize(batch.len() * width, false);
            self.filters.evaluate_many(&tile, batch, &mut self.matches);
            if filtered && width == 1 {
                visit_hits(&self.matches, |i| apply(offset + i, &[true]));
            } else {
                for (i, row) in self.matches.chunks_exact(width).enumerate() {
                    if filtered && matches!(row, [false, false] | [false, false, false] | [false, false, false, false])
                    {
                        continue;
                    }
                    apply(offset + i, row);
                }
            }
            offset += batch.len();
        }
    }
}

impl LayerPlan {
    fn visit(
        &self,
        properties: &mut PropertyRows<'_>,
        accepted: &mut Vec<u64>,
        matches: &[bool],
        ctx: &EvalContext,
        filter_zoom: f64,
        mut visit: impl FnMut(usize, &[Value]),
    ) {
        let width = self.keys.len();
        if width == 0 {
            self.selection.visit(matches, accepted, |row| visit(row, &[]));
            return;
        }
        let mut bound = None;
        self.selection.visit(matches, accepted, |row| {
            if filter_zoom.is_finite() && ctx.environment.globals.zoom.is_finite() {
                let ready = *bound.get_or_insert_with(|| properties.bind(ctx.properties()));
                properties.row(ctx, ready, row * width..(row + 1) * width);
            } else {
                properties.output.clear();
                properties.output.extend((row * width..(row + 1) * width).map(|i| match self.properties.outputs[i] {
                    Output::Direct(id) => self.properties.direct[id].evaluate(ctx),
                    Output::Expression(id) => self.properties.programs[id].expr.evaluate(ctx),
                }));
            }
            visit(row, &properties.output);
        });
    }
}

#[test]
fn image_lookup_only_serializes_image_dependent_plans() {
    use serde_json::json;
    let features = ["cafe", "park"].map(|name| {
        let props = crate::Object::from_iter([("icon".into(), Value::String(name.into()))]);
        Feature::new(Properties::Object(Arc::new(props)))
    });
    for (icon, reads_images) in [
        (json!("cafe"), false),
        (json!("{icon}-11"), false),
        (json!(["get", "icon"]), false),
        (json!(["match", ["get", "icon"], "cafe", "cup", "tree"]), false),
        (json!({"stops":[[0,"small"],[10,"large"]]}), false),
        (json!(["image", ["get", "icon"]]), true),
    ] {
        let style = super::Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},
            "layers":[{"id":"icons","type":"symbol","source":"s","filter":["has","icon"],
                "layout":{"icon-image":icon}}]}))
        .unwrap();
        let plan = LayerPlan::new(style.layers(), [Layout::IconImage]).unwrap();
        assert_eq!(plan.inputs.contains(D::AVAILABLE_IMAGES), reads_images, "{icon}");
        let calls = core::cell::Cell::new(0);
        let lookup = |name: &str| {
            calls.set(calls.get() + 1);
            name == "cafe"
        };
        let env = Environment::at_zoom(5.).with_image_lookup(&lookup);
        let mut single = plan.scan(&env);
        let mut expected = Vec::new();
        for (i, feature) in features.iter().enumerate() {
            single.evaluate(feature, |layer, row| expected.push((i, layer, row[0].to_json(), calls.get()))).unwrap();
        }
        assert_eq!(expected.len(), features.len());
        calls.set(0);
        let mut bulk = plan.scan(&env);
        let mut actual = Vec::new();
        bulk.evaluate_many(&features, |i, layer, row| actual.push((i, layer, row[0].to_json(), calls.get()))).unwrap();
        assert_eq!(actual, expected, "{icon}");
        assert_eq!(calls.get(), if reads_images { features.len() } else { 0 }, "{icon}");
        // One filter and two object features use two match slots only on the batch path.
        assert_eq!(bulk.matches.len(), if reads_images { 1 } else { features.len() }, "{icon}");
    }
}

#[test]
fn scan_allocates_only_for_expressions_and_reuses_only_repeated_scalars() {
    use serde_json::json;
    let doc = super::Style::parse_lenient(json!({"layers":[
        {"id":"a","type":"line","filter":["has","a"],"paint":{
            "line-width":["number",["get","w"],1],"line-offset":["number",["get","d"],0]}},
        {"id":"b","type":"line","paint":{"line-width":["number",["get","w"],1]}}
    ]}));
    let keys = [Paint::LineWidth, Paint::LineBlur, Paint::LineOffset];
    let plan = LayerPlan::new(doc.layers(), keys).unwrap();
    let mut scan = plan.scan(&Environment::at_zoom(3.));
    assert_eq!(scan.properties.states.len(), 2);
    assert_eq!(scan.properties.shared.len(), 1);
    for (w, first) in [(2., true), (4., false), (6., true)] {
        let mut props = crate::Object::from_iter([("w".into(), Value::Number(w)), ("d".into(), Value::Number(3.))]);
        if first {
            props.insert("a".into(), Value::Bool(true));
        }
        let feature = crate::Feature::new(Properties::Object(Arc::new(props)));
        let mut rows = Vec::new();
        scan.evaluate(&feature, |i, values| {
            rows.push(i);
            assert_eq!(values[0].as_f64(), Some(w));
            assert_eq!(values[1].as_f64(), Some(0.));
            assert_eq!(values[2].as_f64(), Some(if i == 0 { 3. } else { 0. }));
        })
        .unwrap();
        assert_eq!(rows, if first { vec![0, 1] } else { vec![1] });
        assert_eq!(scan.properties.touched.len(), 1);
    }
}

#[test]
fn scans_select_filter_intervals_at_the_filter_zoom() {
    let doc = super::Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"roads","type":"line","filter":["step",["zoom"],false,10,true,12,false]}
    ]}));
    let plan = LayerPlan::new(doc.layers(), [Paint::LineWidth]).unwrap();
    assert!(plan.filters.cached_count() == 0);
    let first = plan.scan(&Environment::at_zoom(10.));
    let adjacent = plan.scan(&Environment::at_zoom(12.));
    let overzoom = plan.scan(&Environment::at_zoom(15.).with_filter_zoom(11.75));
    assert_eq!(first.filters.filter_plan().zoom_range(), 10.0..12.0);
    assert!(core::ptr::eq(first.filters.filter_plan(), overzoom.filters.filter_plan()));
    assert!(!core::ptr::eq(first.filters.filter_plan(), adjacent.filters.filter_plan()));
    let mut nonfinite = plan.scan(&Environment::at_zoom(f64::NAN));
    assert!(nonfinite.filters.filter_plan().zoom_range().is_empty());
    nonfinite.evaluate(&Feature::default(), |_, _| {}).unwrap();
    assert_eq!(plan.filters.cached_count(), 2);
}

#[test]
#[cfg(all(feature = "std", not(target_family = "wasm")))]
fn concurrent_scans_share_warm_filter_intervals() {
    let doc = super::Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"roads","type":"line","filter":["step",["zoom"],false,10,true]}
    ]}));
    let plan = LayerPlan::new(doc.layers(), [Paint::LineWidth]).unwrap();
    let warm = [9., 10.].map(|z| plan.filters.at(z));
    let start = std::sync::Barrier::new(4);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                start.wait();
                for i in 0..256 {
                    let scan = plan.scan(&Environment::at_zoom(9.5 + (i % 2) as f64));
                    assert!(core::ptr::eq(scan.filters.filter_plan(), warm[i % 2].as_ref()));
                }
            });
        }
    });
}

#[test]
fn step_intervals_are_bounded_and_eviction_preserves_live_scans() {
    let doc = super::Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"roads","type":"line","filter":["step",["zoom"],true,10,false,10.2,false,10.4,false,10.6,false,10.8,false]}
    ]}));
    let plan = LayerPlan::new(doc.layers(), [Paint::LineWidth]).unwrap();
    let mut first = plan.scan(&Environment::at_zoom(9.5));
    for i in 0..10 {
        let zoom = 10. + i as f64 / 10.;
        let mut scan = plan.scan(&Environment::at_zoom(zoom));
        assert!(scan.filters.filter_plan().zoom_range().contains(&zoom));
        scan.evaluate(&Feature::default(), |_, _| panic!()).unwrap();
    }
    assert_eq!(plan.filters.cached_count(), 4);
    let again = plan.scan(&Environment::at_zoom(9.5));
    assert!(!core::ptr::eq(first.filters.filter_plan(), again.filters.filter_plan()));
    let mut hits = Vec::new();
    first.evaluate(&Feature::default(), |layer, _| hits.push(layer)).unwrap();
    assert_eq!(hits, [0]);
}

#[test]
fn property_rows_follow_dictionary_changes_and_skip_feature_state() {
    let doc = super::Style::parse_lenient(serde_json::json!({"layers":[
        {"id":"a","type":"line","paint":{
            "line-width":["+",["number",["get","w"],0],["number",["get","d"],0]],
            "line-offset":["number",["get","d"],0],
            "line-blur":["number",["feature-state","blur"],0]}}
    ]}));
    let layer = &doc.layers()[0];
    let plan = layer.prepare_properties([Paint::LineWidth, Paint::LineOffset]).unwrap();
    let mut scan = plan.scan(&Environment::at_zoom(3.));
    let table = |w| {
        Arc::new(TagTable::new(
            vec!["w".into(), "d".into()],
            vec![Value::Number(w), Value::Number(2.)],
            vec![0, 0, 1, 1, 0, 1],
        ))
    };
    let first = table(5.);
    for (dict, width) in [(first.clone(), 7.), (table(10.), 12.), (first, 7.)] {
        let f = Feature::new(Properties::tags(dict.clone(), 0..4));
        for _ in 0..4 {
            assert_eq!(scan.evaluate(&f)[0].as_f64(), Some(width));
        }
        assert!(scan.cache.reused);
        assert_eq!(scan.cache.offsets.len(), 1);
        let missing = Feature::new(Properties::tags(dict.clone(), 0..2));
        let duplicate = Feature::new(Properties::tags(dict, 0..6));
        for _ in 0..2 {
            assert_eq!(scan.evaluate(&missing)[0].as_f64(), Some(width - 2.));
            assert_eq!(scan.evaluate(&duplicate)[0].as_f64(), Some(4.));
            assert_eq!(scan.evaluate(None)[0].as_f64(), Some(0.));
            assert_eq!(scan.evaluate(&f)[0].as_f64(), Some(width));
        }
    }
    let plan = layer.prepare_properties([Paint::LineWidth, Paint::LineBlur]).unwrap();
    let mut scan = plan.scan(&Environment::at_zoom(3.));
    let f = Feature::new(Properties::tags(table(5.), 0..4));
    for blur in [1., 2., 1., 3., 2.] {
        let state = crate::Object::from_iter([("blur".into(), Value::Number(blur))]);
        assert_eq!(scan.evaluate_with_state(&f, &state)[1].as_f64(), Some(blur));
    }
    assert!(scan.cache.values.is_empty());
}

#[test]
fn script_support_observes_the_visitor_and_the_scan_environment() {
    use serde_json::json;
    let style = super::Style::parse(json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},
        "layers":[{"id":"names","type":"symbol","source":"s","filter":["is-supported-script","東京"],
            "layout":{"text-size":["case",["is-supported-script","العربية"],20,10]}}]}))
    .unwrap();
    let plan = LayerPlan::new(style.layers(), [Layout::TextSize]).unwrap();
    let features = [Feature::default(), Feature::default(), Feature::default()];
    let count = core::cell::Cell::new(0);
    let check = |s: &str| match s {
        "東京" => count.get() < 2,
        "العربية" => count.get() == 1,
        _ => panic!("unexpected text"),
    };
    let env = Environment::default().with_supported_script(&check);
    let mut sizes = Vec::new();
    plan.scan(&env)
        .evaluate_many(&features, |i, _, row| {
            assert_eq!(i, count.get());
            sizes.push(row[0].as_f64().unwrap());
            count.set(i + 1);
        })
        .unwrap();
    assert_eq!(sizes, [10., 20.]);
    let mut defaults = Vec::new();
    plan.scan(&Environment::default())
        .evaluate_many(&features, |_, _, row| defaults.push(row[0].as_f64().unwrap()))
        .unwrap();
    assert_eq!(defaults, [20.; 3]);
}

#[test]
fn single_key_global_state_expression_uses_tag_dictionary_memo() {
    use serde_json::json;
    let doc = super::Style::parse_lenient(json!({
        "state": {"scale": {"default": 2}},
        "layers": [{
            "id": "roads",
            "type": "line",
            "paint": {
                "line-width": ["*", ["number", ["get", "w"], 1], ["number", ["global-state", "scale"], 1]]
            }
        }]
    }));
    let plan = doc.layers()[0].prepare_properties([Paint::LineWidth]).unwrap();
    assert!(matches!(plan.programs[0].memo, Memo::Tag(0)));

    let table = Arc::new(TagTable::new(vec!["w".into()], vec![Value::Number(3.), Value::Number(5.)], vec![0, 0, 0, 1]));
    let f0 = Feature::new(Properties::tags(table.clone(), 0..2));
    let f1 = Feature::new(Properties::tags(table, 2..4));

    let mut default_scan = plan.scan(&Environment::at_zoom(12.));
    assert_eq!(default_scan.evaluate(&f0)[0].as_f64(), Some(6.));
    assert_eq!(default_scan.evaluate(&f0)[0].as_f64(), Some(6.));
    assert_eq!(default_scan.evaluate(&f1)[0].as_f64(), Some(10.));
    assert_eq!(default_scan.rows.states[0].dictionary.len(), 2);

    let override_state = crate::GlobalState::from_values(&json!({"scale": 4})).unwrap();
    let mut override_scan = plan.scan(&Environment::at_zoom(12.).with_global_state(override_state));
    assert_eq!(override_scan.evaluate(&f0)[0].as_f64(), Some(12.));
    assert_eq!(override_scan.evaluate(&f1)[0].as_f64(), Some(20.));
}

#[test]
fn continuous_color_scan_reuses_exclusive_arc_without_aliasing() {
    use serde_json::json;
    let doc = super::Style::parse_lenient(json!({
        "layers": [{
            "id": "ramp",
            "type": "fill",
            "paint": {
                "fill-color": ["interpolate", ["linear"], ["number", ["get", "x"], 0], 0, "#000000", 1, "#ffffff"]
            }
        }]
    }));
    let layer = &doc.layers()[0];
    let plan = layer.prepare_properties([Paint::FillColor]).unwrap();
    let count = 128u32;
    let values = (0..count).map(|i| Value::Number(f64::from(i) / f64::from(count))).collect();
    let tags = (0..count).flat_map(|i| [0, i]).collect();
    let table = Arc::new(TagTable::new(vec!["x".into()], values, tags));
    let features: Vec<_> =
        (0..count).map(|i| Feature::new(Properties::tags(table.clone(), 2 * i..2 * i + 2))).collect();

    let mut scan = plan.scan(&Environment::at_zoom(10.));
    // Fill the 64-entry per-tag dictionary cache first.
    for f in &features[..64] {
        assert!(matches!(scan.evaluate(f), [Value::Color(_)]));
    }
    // Uncached continuous features reuse one exclusive Arc<Color> allocation.
    let Value::Color(first) = &scan.evaluate(&features[64])[0] else { panic!() };
    let reused_ptr = Arc::as_ptr(first);
    for (offset, f) in features[65..100].iter().enumerate() {
        let Value::Color(c) = &scan.evaluate(f)[0] else { panic!() };
        assert_eq!(Arc::as_ptr(c), reused_ptr);
        let expected = f64::from(65 + offset as u32) / f64::from(count);
        assert!((c.rgba()[0] - expected).abs() < 1e-12);
    }

    // Interleaving a dictionary cache hit preserves the exclusive slot for the next uncached feature.
    let Value::Color(cached) = &scan.evaluate(&features[0])[0] else { panic!() };
    assert_ne!(Arc::as_ptr(cached), reused_ptr);
    let Value::Color(after_hit) = &scan.evaluate(&features[100])[0] else { panic!() };
    assert_eq!(Arc::as_ptr(after_hit), reused_ptr);

    // Retaining a result prevents in-place mutation and allocates a fresh slot instead.
    let retained = scan.evaluate(&features[101])[0].clone();
    let Value::Color(retained_color) = &retained else { panic!() };
    let retained_rgba = retained_color.rgba();
    let Value::Color(next) = &scan.evaluate(&features[102])[0] else { panic!() };
    assert_ne!(Arc::as_ptr(next), Arc::as_ptr(retained_color));
    assert_eq!(retained_color.rgba(), retained_rgba);

    // LayerScan shares the same PropertyRows slot reuse.
    let layer_plan = LayerPlan::new(doc.layers(), [Paint::FillColor]).unwrap();
    let mut layer_scan = layer_plan.scan(&Environment::at_zoom(10.));
    for f in &features[..64] {
        layer_scan.evaluate(f, |_, _| {}).unwrap();
    }
    let mut layer_ptr = core::ptr::null();
    layer_scan
        .evaluate(&features[64], |_, row| {
            let Value::Color(c) = &row[0] else { panic!() };
            layer_ptr = Arc::as_ptr(c);
        })
        .unwrap();
    for f in &features[65..80] {
        layer_scan
            .evaluate(f, |_, row| {
                let Value::Color(c) = &row[0] else { panic!() };
                assert_eq!(Arc::as_ptr(c), layer_ptr);
            })
            .unwrap();
    }
}
