//! Bind filter and property plans to one stream of features.
use super::{
    Property, PropertyPlan, grouped,
    property::PropertyRows,
    selection::{LayerSelection, visit_hits},
    tiles,
};
use crate::{
    Dependencies as D, Environment, EvalContext, Feature, Value,
    compiler::fused::FilterWorker,
    expr::ScanInput,
    hash::HashMap,
    plan::FilterPlan,
    style::{Key, Layer},
};
use alloc::{string::String, sync::Arc, vec::Vec};

#[cfg(test)]
mod tests;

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
    /// Zero-based index in the input to the constructor, or zero for [`crate::style::Layer::try_property_plan`].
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
    /// The caller did not supply a spatial evaluator.
    MissingEvaluator,
}

impl core::fmt::Display for LayerScanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::FeatureStateRequired => "feature state required, use evaluate_with_state",
            Self::MissingEvaluator => "spatial evaluation requires a host",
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
    pub(super) group_keys: Option<grouped::GroupKeys>,
    filters: FilterPlan,
    selection: LayerSelection,
    properties: PropertyPlan,
    pub(super) keys: Vec<Property>,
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

    /// Select existing layers from a [`crate::style::Style`], including incremental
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
        let mut output = 0;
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
                if !self.properties.matches_output(output, value) {
                    return false;
                }
                output += 1;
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

pub(super) const DEFAULT_TILE_BUDGET: usize = 256 * 1024;

/// One worker's filter and output buffers.
pub struct LayerScan<'a> {
    pub(super) environment: Environment<'a>,

    pub(super) plan: &'a LayerPlan,
    pub(super) tiles: tiles::TileCache,
    pub(super) filter_zoom: f64,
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

    /// Evaluate spatial rows using original host indices. The visitor receives
    /// the caller's index, including for repeated or reordered rows. Each tuple
    /// pairs that index with its feature. For feature state use [Self::evaluate_spatial].
    pub fn evaluate_many_spatial(
        &mut self,
        host: &dyn crate::spatial::SpatialEvaluator,
        rows: &[(usize, &Feature)],
        mut visit: impl FnMut(usize, usize, &[Value]),
    ) -> Result<(), LayerScanError> {
        if self.plan.inputs.contains(D::FEATURE_STATE) {
            return Err(LayerScanError::FeatureStateRequired);
        }
        let env = EvalContext::from(&self.environment);
        let row = crate::spatial::Row { host, index: 0 };
        if self.plan.inputs.contains(D::GEOMETRY) {
            self.batch_with_host(
                env,
                Some(&row),
                rows.len(),
                |i| ScanInput::Indexed(&rows[i]),
                |i, l, v| visit(rows[i].0, l, v),
            );
        } else {
            self.evaluate_batch(env, rows.len(), |i| ScanInput::Full(rows[i].1), |i, l, v| visit(rows[i].0, l, v));
        }
        Ok(())
    }
    /// Visit accepted layers in input order with no feature state.
    /// Each row contains values in the requested order.
    pub fn evaluate(&mut self, feature: &Feature, visit: impl FnMut(usize, &[Value])) -> Result<(), LayerScanError> {
        self.run(feature, None, visit)
    }

    /// Visit one spatial row. Supply feature state for plans that require it.
    pub fn evaluate_spatial(
        &mut self,
        feature: &Feature,
        state: Option<&crate::Object>,
        row: &crate::spatial::Row,
        visit: impl FnMut(usize, &[Value]),
    ) -> Result<(), LayerScanError> {
        if self.plan.inputs.contains(D::FEATURE_STATE) && state.is_none() {
            return Err(LayerScanError::FeatureStateRequired);
        }
        let mut ctx = EvalContext::from(&self.environment).with_feature(feature);
        ctx.feature_state = state;
        self.context_with_host(&ctx, Some(row), visit);
        Ok(())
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
        if self.plan.inputs.contains(D::GEOMETRY) {
            return Err(LayerScanError::MissingEvaluator);
        }
        let mut ctx = EvalContext::from(&self.environment).with_feature(feature);
        ctx.feature_state = state;

        self.evaluate_context(&ctx, visit);
        Ok(())
    }

    pub(super) fn evaluate_context(&mut self, ctx: &EvalContext, visit: impl FnMut(usize, &[Value])) {
        self.context_with_host(ctx, None, visit)
    }
    fn context_with_host(
        &mut self,
        ctx: &EvalContext,
        host: Option<&crate::spatial::Row>,
        visit: impl FnMut(usize, &[Value]),
    ) {
        let filter_zoom = self.filter_zoom;
        self.matches.truncate(self.plan.filters.filter_count());
        if filter_zoom.to_bits() == ctx.environment.globals.zoom.to_bits() {
            self.filters.with_host(ctx, &mut self.matches, host);
        } else {
            let mut tile = ctx.clone();
            tile.set_zoom(filter_zoom);
            self.filters.with_host(&tile, &mut self.matches, host);
        }
        self.plan.visit(&mut self.properties, &mut self.accepted, &self.matches, (ctx, host), filter_zoom, visit);
    }

    /// Visit matching layers in feature order, then plan order. The callback receives
    /// the feature index, layer index and values in requested property order.
    /// For filter-only plans and line paint, features may reuse matching layers and values when all
    /// relevant inputs agree. See [Self::with_cache_budget] for cross-tile reuse.
    ///
    /// # Errors
    /// Rejects plans that read feature state and spatial inputs missing a provider
    /// before emitting any rows. Use [Self::evaluate_with_state] for stateful paint.
    pub fn evaluate_many(
        &mut self,
        features: &[Feature],
        visit: impl FnMut(usize, usize, &[Value]),
    ) -> Result<(), LayerScanError> {
        if self.plan.inputs.contains(D::FEATURE_STATE) {
            return Err(LayerScanError::FeatureStateRequired);
        }
        if self.plan.inputs.contains(D::GEOMETRY) {
            return Err(LayerScanError::MissingEvaluator);
        }
        let ctx = EvalContext::from(&self.environment);
        self.evaluate_batch(ctx, features.len(), |i| ScanInput::Full(&features[i]), visit);
        Ok(())
    }

    pub(super) fn evaluate_batch<'a>(
        &mut self,
        local: EvalContext<'a>,
        len: usize,
        at: impl Fn(usize) -> ScanInput<'a>,
        visit: impl FnMut(usize, usize, &[Value]),
    ) {
        self.batch_with_host(local, None, len, at, visit)
    }
    fn batch_with_host<'a>(
        &mut self,
        mut local: EvalContext<'a>,
        host: Option<&crate::spatial::Row>,
        len: usize,
        at: impl Fn(usize) -> ScanInput<'a>,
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
            for i in 0..len {
                local.set_input(at(i));
                self.context_with_host(&local, host, |layer, row| visit(i, layer, row));
            }
            return;
        }
        let mut offset = self.grouped_inputs(&mut local, len, &at, &mut visit);
        if offset == len {
            return;
        }
        let filtered = self.plan.selection.can_skip_empty();
        let mut tile = local.clone();
        tile.set_input(None);
        tile.set_zoom(filter_zoom);
        let mut apply = |i: usize, matches: &[bool]| {
            local.set_input(at(i));
            self.plan.visit(
                &mut self.properties,
                &mut self.accepted,
                matches,
                (&local, host),
                filter_zoom,
                |layer, row| visit(i, layer, row),
            );
        };
        if filtered && offset == 0 {
            offset = self.filters.visit_matching_prefix(&tile, len, &at, &mut apply);
        }
        // Reuse the single-feature buffer. Bound the matrix to 32 KiB or one wider row.
        let rows = (32 * 1024 / width).max(1);
        while offset < len {
            let count = rows.min(len - offset);
            self.matches.resize(count * width, false);
            self.filters.evaluate_rows(&tile, host, count, |i| at(offset + i), &mut self.matches);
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
            offset += count;
        }
    }
}

impl LayerPlan {
    fn visit(
        &self,
        properties: &mut PropertyRows<'_>,
        accepted: &mut Vec<u64>,
        matches: &[bool],
        (ctx, host): (&EvalContext, Option<&crate::spatial::Row>),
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
            let range = row * width..(row + 1) * width;
            let values = if filter_zoom.is_finite() && ctx.environment.globals.zoom.is_finite() {
                let ready = *bound.get_or_insert_with(|| properties.bind(ctx.properties()));
                properties.row(ctx, ready, range, host)
            } else {
                properties.unprepared(ctx, range, host)
            };
            visit(row, values);
        });
    }
}
