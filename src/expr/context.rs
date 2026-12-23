//! Camera inputs and per-feature evaluation state.
use super::{CanonicalTileId, Feature, FeatureParts, GeometryType, Properties, PropertyRef};
use crate::{Object, Value};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Camera inputs and dynamic global state. Start from [`Globals::at_zoom`] and chain the `with_` methods.
#[derive(Debug, Clone)]
#[non_exhaustive]
#[must_use]
pub struct Globals {
    /// Defaults to zoom 0. Pass `f64::NAN` to represent an unspecified zoom.
    pub zoom: f64,
    /// Camera pitch in degrees for symbol filters. Defaults to zero.
    pub pitch: f64,
    /// Camera bearing in degrees for symbol filters. Defaults to zero.
    pub bearing: f64,
    /// Symbol depth relative to the map center. Defaults to one.
    pub distance_from_camera: f64,
    /// Overrides for expressions compiled with dynamic global state.
    pub global_state: Option<crate::GlobalState>,
    pub(crate) state_defaults: Option<Arc<Object>>,
}

impl Default for Globals {
    fn default() -> Self {
        Self { zoom: 0., pitch: 0., bearing: 0., distance_from_camera: 1., global_state: None, state_defaults: None }
    }
}

impl Globals {
    /// Set the symbol depth along the camera view, divided by the depth at the map center.
    /// An unpitched map has a ratio of one everywhere.
    pub fn with_distance_from_camera(mut self, distance: f64) -> Self {
        self.distance_from_camera = distance;
        self
    }

    pub(crate) fn lookup_state<'a>(&'a self, key: &str, defaults: Option<&'a Object>) -> &'a Value {
        self.global_state
            .as_ref()
            .and_then(|s| s.values().get(key))
            // As in GL JS, setting a key to null resets it to the declared default.
            .filter(|value| !matches!(value, Value::Null))
            .or_else(|| defaults.and_then(|s| s.get(key)))
            .unwrap_or(&Value::Null)
    }

    /// Use the supplied camera zoom and defaults for the other inputs.
    pub fn at_zoom(zoom: f64) -> Self {
        Self { zoom, ..Self::default() }
    }

    /// Set overrides for dynamic global state.
    pub fn with_global_state(mut self, state: crate::GlobalState) -> Self {
        self.global_state = Some(state);
        self
    }

    /// Camera pitch in degrees for symbol filters.
    pub fn with_pitch(mut self, pitch: f64) -> Self {
        self.pitch = pitch;
        self
    }

    /// Camera bearing in degrees for symbol filters.
    pub fn with_bearing(mut self, bearing: f64) -> Self {
        self.bearing = bearing;
        self
    }
}

/// Camera, global state and sprite resources shared across features and tiles.
/// Cloning this snapshot shares the state and borrows the same image resources.
#[derive(Clone, Default)]
#[non_exhaustive]
#[must_use]
pub struct Environment<'a> {
    /// Camera and global state inputs.
    pub globals: Globals,
    /// Optional tile zoom for layer filters. Paint still uses the display zoom.
    pub filter_zoom: Option<f64>,
    /// Image names used when no lookup callback is supplied.
    pub available_images: Option<&'a [String]>,
    /// Query an existing sprite dictionary. Takes precedence over `available_images`.
    pub image_lookup: Option<&'a (dyn Fn(&str) -> bool + Sync)>,
    /// Host text shaping support for `is-supported-script`. Defaults to accepting all text.
    pub supported_script: Option<&'a (dyn Fn(&str) -> bool + Sync)>,
}

impl<'a> Environment<'a> {
    /// Start with the given camera and state inputs.
    pub fn new(globals: Globals) -> Self {
        Self { globals, ..Self::default() }
    }

    /// Start at the given display zoom.
    pub fn at_zoom(zoom: f64) -> Self {
        Self::new(Globals::at_zoom(zoom))
    }

    /// Camera bearing in degrees.
    pub fn with_bearing(mut self, bearing: f64) -> Self {
        self.globals.bearing = bearing;
        self
    }

    /// Camera pitch in degrees.
    pub fn with_pitch(mut self, pitch: f64) -> Self {
        self.globals.pitch = pitch;
        self
    }

    /// Symbol depth along the camera view, divided by the depth at the map center.
    /// An unpitched map has a ratio of one everywhere.
    pub fn with_distance_from_camera(mut self, distance: f64) -> Self {
        self.globals.distance_from_camera = distance;
        self
    }

    /// Inputs for evaluating one expression or property in this environment. Set the feature,
    /// its state and the tile on the result; the shared inputs stay as configured here.
    ///
    /// ```
    /// use ml_style_vm::{Environment, Feature, compile_expression};
    /// use serde_json::json;
    /// let check = |text: &str| text.is_ascii();
    /// let env = Environment::at_zoom(14.0).with_bearing(30.0).with_supported_script(&check);
    /// let expr = compile_expression(&json!(["is-supported-script", "東京"]), &json!({"type": "boolean"}), None)?;
    /// let feature = Feature::default();
    /// assert!(!expr.evaluate(&env.context().with_feature(&feature)).is_truthy());
    /// # Ok::<(), ml_style_vm::ParseErrors>(())
    /// ```
    pub fn context(&self) -> EvalContext<'a> {
        EvalContext::from(self)
    }

    /// Set the zoom used by filter plans, filter groups and layer scans. Defaults to the display zoom.
    /// Pass the integer tile zoom used for filtering, including any overscaling.
    /// Evaluating an expression directly, including a compiled filter, uses the context zoom.
    pub fn with_filter_zoom(mut self, zoom: f64) -> Self {
        self.filter_zoom = Some(zoom);
        self
    }

    /// Supply overrides for dynamically compiled expressions.
    pub fn with_global_state(mut self, state: crate::GlobalState) -> Self {
        self.globals.global_state = Some(state);
        self
    }

    /// Image names used when no lookup callback is supplied.
    pub fn with_available_images(mut self, images: &'a [String]) -> Self {
        self.available_images = Some(images);
        self
    }

    /// Query an existing sprite dictionary. Takes precedence over the available images.
    /// Each image availability check calls the lookup, including repeated
    /// checks of the same name during a batch. Skipped branches make no calls.
    /// The lookup must be `Sync` so the environment can be shared across threads.
    pub fn with_image_lookup(mut self, lookup: &'a (dyn Fn(&str) -> bool + Sync)) -> Self {
        self.image_lookup = Some(lookup);
        self
    }

    /// Ask the host whether it can render the entire input string legibly.
    /// Without a callback, `is-supported-script` returns true.
    /// The callback must be `Sync` so the environment can be shared across threads.
    pub fn with_supported_script(mut self, check: &'a (dyn Fn(&str) -> bool + Sync)) -> Self {
        self.supported_script = Some(check);
        self
    }
}

impl<'a> From<&Environment<'a>> for EvalContext<'a> {
    fn from(env: &Environment<'a>) -> Self {
        Self { environment: env.clone(), ..Self::default() }
    }
}

// Borrow the data required by each kind of scan. Only full features can
// supply coordinates, and filter matches never need a feature ID.
#[derive(Clone, Copy)]
pub(crate) enum ScanInput<'a> {
    Full(&'a Feature),
    Parts(FeatureParts<'a>),
    Filter(&'a Properties, GeometryType),
}

impl<'a> ScanInput<'a> {
    #[inline]
    pub(crate) fn properties(self) -> &'a Properties {
        match self {
            Self::Full(f) => &f.properties,
            Self::Parts(p) => p.properties,
            Self::Filter(properties, _) => properties,
        }
    }

    #[inline]
    pub(crate) fn geometry_type(self) -> Option<GeometryType> {
        match self {
            Self::Full(f) => f.geometry_type,
            Self::Parts(p) => p.geometry_type,
            Self::Filter(_, kind) => Some(kind),
        }
    }
}

/// Inputs for one evaluation. Build it once with [`EvalContext::at_zoom`] and the `with_`
/// methods, then reuse it across features with [`EvalContext::set_feature`].
#[derive(Clone, Default)]
#[non_exhaustive]
#[must_use]
pub struct EvalContext<'a> {
    pub(crate) environment: Environment<'a>,
    /// Input to `heatmap-density`.
    pub heatmap_density: Option<f64>,
    /// Input to `elevation`.
    pub elevation: Option<f64>,
    /// Fraction along the line for `line-progress`.
    pub line_progress: Option<f64>,
    /// Running result read by `accumulated`.
    pub accumulated: Option<Value>,

    pub(crate) input: Option<ScanInput<'a>>,
    pub(crate) feature_state: Option<&'a Object>,
    /// Tile used to locate feature geometry for spatial expressions.
    pub canonical: Option<CanonicalTileId>,
}

impl<'a> EvalContext<'a> {
    /// Start at zoom 0 with one feature. Use [`Self::at_zoom`] and [`Self::with_feature`] for other zooms.
    pub fn new(feature: &'a Feature) -> Self {
        Self::default().with_feature(feature)
    }

    /// Use the supplied camera zoom and defaults for the other inputs.
    pub fn at_zoom(zoom: f64) -> Self {
        Self::with_globals(Globals::at_zoom(zoom))
    }

    /// Start with the given global inputs and no feature.
    pub fn with_globals(globals: Globals) -> Self {
        Self { environment: Environment::new(globals), ..Self::default() }
    }

    /// Shared inputs for this evaluation.
    pub fn environment(&self) -> &Environment<'a> {
        &self.environment
    }

    /// Camera and state inputs for this evaluation.
    pub fn globals(&self) -> &Globals {
        &self.environment.globals
    }

    /// Change the display zoom while preserving the other inputs.
    pub fn set_zoom(&mut self, zoom: f64) {
        self.environment.globals.zoom = zoom;
    }

    /// Replace camera and state inputs for individual evaluations.
    pub fn set_globals(&mut self, globals: Globals) {
        self.environment.globals = globals;
    }

    /// Set the density at the current heatmap sample.
    pub fn with_heatmap_density(mut self, density: f64) -> Self {
        self.heatmap_density = Some(density);
        self
    }

    /// Set the elevation at the current sample.
    pub fn with_elevation(mut self, elevation: f64) -> Self {
        self.elevation = Some(elevation);
        self
    }

    /// Set the fraction along the current line.
    pub fn with_line_progress(mut self, progress: f64) -> Self {
        self.line_progress = Some(progress);
        self
    }

    /// Set the running result of a cluster reduction.
    pub fn with_accumulated(mut self, value: Value) -> Self {
        self.accumulated = Some(value);
        self
    }

    /// The current feature, if any.
    pub fn feature(&self) -> Option<&'a Feature> {
        match self.input {
            Some(ScanInput::Full(f)) => Some(f),
            _ => None,
        }
    }

    /// State supplied for the current evaluation.
    pub fn feature_state(&self) -> Option<&'a Object> {
        self.feature_state
    }

    /// Select a feature and clear the previous feature state. Pass `None` to clear both.
    pub fn set_feature(&mut self, feature: impl Into<Option<&'a Feature>>) {
        self.set_input(feature.into().map(ScanInput::Full));
    }

    #[inline]
    pub(crate) fn set_input(&mut self, input: impl Into<Option<ScanInput<'a>>>) {
        self.input = input.into();
        self.feature_state = None;
    }

    /// Set the current feature's state, or clear it with `None`.
    pub fn set_feature_state(&mut self, state: impl Into<Option<&'a Object>>) {
        self.feature_state = state.into();
    }

    /// Replace both inputs together when iterating over features with individual state.
    pub fn set_feature_with_state(&mut self, feature: &'a Feature, state: &'a Object) {
        self.set_feature(feature);
        self.feature_state = Some(state);
    }

    /// Select a feature and its state together.
    pub fn with_feature_with_state(mut self, feature: &'a Feature, state: &'a Object) -> Self {
        self.set_feature_with_state(feature, state);
        self
    }

    /// Select a feature, clearing any previous feature state.
    /// Use [`Self::with_feature_with_state`] to supply both inputs together.
    pub fn with_feature(mut self, feature: &'a Feature) -> Self {
        self.set_feature(feature);
        self
    }

    /// Select borrowed feature parts without constructing a [`Feature`] or cloning its properties.
    /// Clears any full feature and previous feature state. Spatial expressions see no coordinates.
    pub fn set_feature_parts(&mut self, parts: impl Into<Option<FeatureParts<'a>>>) {
        self.set_input(parts.into().map(ScanInput::Parts));
    }

    /// Select borrowed feature parts, clearing any previous feature and state.
    pub fn with_feature_parts(mut self, parts: FeatureParts<'a>) -> Self {
        self.set_feature_parts(parts);
        self
    }

    pub(super) fn spatial_input(&self) -> Option<(&[Vec<[f64; 2]>], CanonicalTileId)> {
        let feature = self.feature()?;
        Some((feature.geometry()?, feature.geometry_tile().or(self.canonical)?))
    }

    /// Fallback tile for unbound coordinates supplied by [Feature::with_geometry].
    pub fn with_canonical(mut self, tile: CanonicalTileId) -> Self {
        self.canonical = Some(tile);
        self
    }

    /// Replace just the global state overrides. Pass `None` to restore the style defaults.
    pub fn set_global_state(&mut self, state: impl Into<Option<crate::GlobalState>>) {
        self.environment.globals.global_state = state.into();
    }

    /// Set runtime overrides for the style's global state defaults.
    pub fn with_global_state(mut self, state: crate::GlobalState) -> Self {
        self.set_global_state(state);
        self
    }

    /// Image names used when no lookup callback is supplied.
    pub fn with_available_images(mut self, images: &'a [String]) -> Self {
        self.environment.available_images = Some(images);
        self
    }

    /// Query an existing sprite dictionary. Takes precedence over the available images.
    /// Each image availability check calls the lookup, including repeated
    /// checks of the same name during a batch. Skipped branches make no calls.
    pub fn with_image_lookup(mut self, lookup: &'a (dyn Fn(&str) -> bool + Sync)) -> Self {
        self.environment.image_lookup = Some(lookup);
        self
    }

    /// Ask the host whether it can render the entire input string legibly.
    /// Without a callback, `is-supported-script` returns true.
    pub fn with_supported_script(mut self, check: &'a (dyn Fn(&str) -> bool + Sync)) -> Self {
        self.environment.supported_script = Some(check);
        self
    }

    pub(crate) fn has_image(&self, name: &str) -> bool {
        match self.environment.image_lookup {
            Some(lookup) => lookup(name),
            None => self.environment.available_images.is_some_and(|list| list.iter().any(|item| item == name)),
        }
    }

    pub(crate) fn resolve_image(&self, name: String) -> Value {
        let available = !name.is_empty() && self.has_image(&name);
        Value::image(name, available)
    }

    #[inline]
    pub(crate) fn properties(&self) -> Option<&'a Properties> {
        self.input.map(ScanInput::properties)
    }

    pub(crate) fn feature_id(&self) -> Option<PropertyRef<'a>> {
        match self.input? {
            ScanInput::Full(f) => f.id.as_ref().map(PropertyRef::from),
            ScanInput::Parts(p) => p.id,
            ScanInput::Filter(..) => None,
        }
    }

    #[inline]
    pub(crate) fn geometry_type(&self) -> Option<GeometryType> {
        self.input?.geometry_type()
    }
}

#[test]
fn switching_to_filter_input_clears_the_previous_feature_and_state() {
    let feature = Feature::default().with_id(Value::Number(7.)).with_geometry_type(GeometryType::Point);
    let state = Object::default();
    let props = Properties::default();
    let mut ctx = EvalContext::default().with_feature_with_state(&feature, &state);
    assert_eq!(ctx.feature_id().and_then(PropertyRef::as_f64), Some(7.));
    ctx.set_input(ScanInput::Filter(&props, GeometryType::LineString));
    assert!(ctx.feature().is_none() && ctx.feature_state().is_none() && ctx.feature_id().is_none());
    assert!(core::ptr::eq(ctx.properties().unwrap(), &props));
    assert_eq!(ctx.geometry_type(), Some(GeometryType::LineString));
    ctx.set_feature(&feature);
    assert_eq!(ctx.feature_id().and_then(PropertyRef::as_f64), Some(7.));
    assert_eq!(ctx.geometry_type(), Some(GeometryType::Point));
    assert!(ctx.feature_state().is_none());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{PropertyRef, Value, compile_expression};
    use alloc::sync::Arc;
    use serde_json::json;

    #[test]
    fn borrowed_parts_replace_features_and_never_inherit_their_state() {
        let feature = Feature::default().with_id(Value::Number(5.)).with_geometry_type(GeometryType::Polygon);
        let props = Properties::default();
        let state = Object::default();
        let mut ctx = EvalContext::default().with_feature_with_state(&feature, &state);
        ctx.set_feature_parts(FeatureParts {
            properties: &props,
            id: Some(PropertyRef::Number(9.)),
            geometry_type: Some(GeometryType::Point),
        });
        assert!(ctx.feature().is_none() && ctx.feature_state().is_none());
        assert!(core::ptr::eq(ctx.properties().unwrap(), &props));
        assert_eq!(ctx.feature_id().and_then(PropertyRef::as_f64), Some(9.));
        assert_eq!(ctx.geometry_type(), Some(GeometryType::Point));
        ctx.set_feature_state(&state);
        ctx.set_feature(&feature);
        assert!(ctx.feature_state().is_none());
        assert_eq!(ctx.feature_id().and_then(PropertyRef::as_f64), Some(5.));
        ctx.set_feature_parts(None);
        assert!(ctx.feature().is_none() && ctx.feature_id().is_none() && ctx.properties().is_none());
        assert_eq!(ctx.geometry_type(), None);
    }

    #[test]
    fn eval_context_with_feature_parts_evaluates_without_feature_wrapper() {
        let mut props = Object::new();
        props.insert("kind".into(), Value::from("road"));
        let properties = Properties::Object(Arc::new(props));
        let mut state = Object::new();
        state.insert("hover".into(), Value::Bool(true));

        let expr = compile_expression(
            &json!([
                "concat",
                ["get", "kind"],
                ":",
                ["geometry-type"],
                ":",
                ["to-string", ["id"]],
                ":",
                ["to-string", ["feature-state", "hover"]]
            ]),
            &json!({"type": "string"}),
            None,
        )
        .unwrap();
        let mut scan = expr.scan();
        let parts = FeatureParts {
            properties: &properties,
            geometry_type: Some(GeometryType::LineString),
            id: Some(PropertyRef::Number(42.0)),
        };
        let mut ctx = EvalContext::at_zoom(10.0).with_feature_parts(parts);
        ctx.set_feature_state(&state);
        assert_eq!(scan.evaluate(&ctx).as_str(), Some("road:LineString:42:true"));
    }
}
