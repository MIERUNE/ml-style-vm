//! Read layer, source and resource declarations from MapLibre style JSON.
//! The resulting layers contain the filter and property programs used for evaluation.

#[cfg(feature = "archive")]
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
mod analysis;
pub(crate) mod batch;
mod compatibility;
mod compiler;
mod edits;
#[cfg(test)]
mod filtered;
mod incremental;
mod limits;
mod migrate;
mod optimize;
#[cfg(test)]
mod prepared;
mod programs;
pub(crate) use programs::Syntax;
pub(crate) mod properties;
pub(crate) mod root;
#[cfg(test)]
mod tests;
mod tokens;
mod validation;

pub use crate::keys::{LayerType, Layout, Light, Paint, Projection, Sky, Terrain, values};
pub use analysis::{SourceRequirements, StyleRequirements};
pub use batch::Property;
use compiler::LayerCompiler;
pub use edits::{LayerChanges, LayerEdit, LayerEditor};
#[cfg(test)]
use filtered::FilteredLayer;
pub use incremental::{Compilation, StyleCompiler};
pub use limits::StyleLimits;
pub use migrate::{MigrationReport, migrate};
pub use optimize::{OptimizationOptions, OptimizationReport, optimize, optimize_with_options};
pub use properties::{Declared, Key, PropertyMap, PropertyName};
pub use root::{RootKey, RootProperties};
pub use tokens::resolve_tokens;
pub(crate) use tokens::token_ranges;
pub(crate) use validation::check_source;
pub use validation::{Diagnostic, DiagnosticCode, Severity, lint, validate};

use crate::{Expression, PropertyValue, Value, hash::HashMap, source::Source};
use alloc::borrow::Cow;
use alloc::sync::Arc;
use serde_json::Value as J;

/// A MapLibre style JSON input accepted by [`Style::parse`].
///
/// Implemented for owned [`serde_json::Value`], borrowed `&serde_json::Value`,
/// and [`alloc::borrow::Cow<'_, serde_json::Value>`]. Passing an owned value
/// moves `sources` and `metadata` into the compiled [`Style`], avoiding a second
/// copy of inline GeoJSON data; moved collections keep their spare capacity.
/// Passing a borrowed value leaves the caller's document intact and copies those
/// retained fields.
#[expect(private_bounds, reason = "Only JSON style values may be passed to Style::parse")]
pub trait StyleInput<'a>: SealedStyleInput<'a> {}

pub(crate) trait SealedStyleInput<'a> {
    fn into_cow(self) -> Cow<'a, J>;
}

impl SealedStyleInput<'static> for J {
    fn into_cow(self) -> Cow<'static, J> {
        Cow::Owned(self)
    }
}
impl StyleInput<'static> for J {}

impl<'a> SealedStyleInput<'a> for &'a J {
    fn into_cow(self) -> Cow<'a, J> {
        Cow::Borrowed(self)
    }
}
impl<'a> StyleInput<'a> for &'a J {}

impl<'a> SealedStyleInput<'a> for Cow<'a, J> {
    fn into_cow(self) -> Cow<'a, J> {
        self
    }
}
impl<'a> StyleInput<'a> for Cow<'a, J> {}

// Look up the original definition once per ref. Do not follow ref chains.
// Duplicate IDs use the last definition, including forward references.
#[derive(Default)]
struct LayerRefs<'a>(HashMap<&'a str, &'a J>);

impl<'a> LayerRefs<'a> {
    fn new(layers: &'a [J]) -> Self {
        if !layers.iter().any(|layer| layer["ref"].is_string()) {
            return Self::default();
        }
        let mut refs = HashMap::with_capacity_and_hasher(layers.len(), Default::default());
        for layer in layers {
            if let Some(id) = layer["id"].as_str() {
                refs.insert(id, layer);
            }
        }
        Self(refs)
    }

    fn parent(&self, layer: &J) -> Option<&'a J> {
        if self.0.is_empty() {
            return None;
        }
        self.0.get(layer["ref"].as_str()?).copied()
    }
}

// Only a missing parent field falls back to the child. Explicit null overrides it.
fn inherited<'a>(layer: &'a J, parent: Option<&'a J>, key: &str) -> Option<&'a J> {
    parent.filter(|_| compatibility::inherits(key)).and_then(|p| p.get(key)).or_else(|| layer.get(key))
}

/// Layers in compilation order. Sharing indices refer to this order.
/// Consume the collection to transfer layers in order to a renderer.
///
/// ```compile_fail
/// fn reorder(mut layers: ml_style_vm::style::CompiledLayers) {
///     layers.reverse();
/// }
/// ```
#[derive(Debug, Clone)]
pub struct CompiledLayers(Vec<Layer>);

impl core::ops::Deref for CompiledLayers {
    type Target = [Layer];
    fn deref(&self) -> &[Layer] {
        &self.0
    }
}

impl<'a> IntoIterator for &'a CompiledLayers {
    type Item = &'a Layer;
    type IntoIter = core::slice::Iter<'a, Layer>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl IntoIterator for CompiledLayers {
    type Item = Layer;
    type IntoIter = alloc::vec::IntoIter<Layer>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.into_iter()
    }
}

impl CompiledLayers {
    /// Compile just the layer declarations and report dropped properties and filters.
    /// Use [StyleCompiler::compile] for full source and document validation.
    pub fn compile(style: &J) -> (Self, Vec<Diagnostic>) {
        LayerCompiler::new(style).compile_with_diagnostics()
    }

    /// A standalone layer with default properties and both sharing indices set to zero.
    pub fn with_defaults(id: &str, ty: LayerType, source: &str) -> Self {
        Self(vec![Layer::with_defaults(id, ty, source)])
    }
}

/// A read-only compiled style. Keep the source JSON in the caller and use
/// [`StyleCompiler::compile`] for successive revisions.
///
/// ```compile_fail
/// fn reorder(doc: &mut ml_style_vm::style::Style) {
///     doc.layers.remove(0);
/// }
/// ```
///
/// ```compile_fail
/// fn replace_state(doc: &mut ml_style_vm::style::Style) {
///     doc.global_state = Default::default();
/// }
/// ```
#[derive(Debug)]
#[non_exhaustive]
pub struct Style {
    /// Human-readable style name, if declared.
    pub(crate) name: Option<String>,
    /// Arbitrary style metadata preserved verbatim, if declared.
    pub(crate) metadata: Option<J>,
    /// Default map center as `[longitude, latitude]`.
    pub(crate) center: Option<[f64; 2]>,
    /// Default center altitude in meters.
    pub(crate) center_altitude: Option<f64>,
    /// Default zoom level.
    pub(crate) zoom: Option<f64>,
    /// Default bearing in degrees.
    pub(crate) bearing: Option<f64>,
    /// Default pitch in degrees.
    pub(crate) pitch: Option<f64>,
    /// Default roll in degrees.
    pub(crate) roll: Option<f64>,
    /// Global transition timing defaults, when declared.
    pub(crate) transition: Option<Transition>,
    /// Global lighting, including defaults when the section is present.
    pub(crate) light: Option<RootProperties<Light>>,
    /// Sky colors and atmospheric blending.
    pub(crate) sky: Option<RootProperties<Sky>>,
    /// Raster DEM source name and exaggeration.
    pub(crate) terrain: Option<RootProperties<Terrain>>,
    /// Projection name or transition state.
    pub(crate) projection: Option<RootProperties<Projection>>,
    /// Source declarations in their original order.
    pub(crate) sources: Vec<(String, Source)>,
    /// Sprite atlases declared by this style.
    pub(crate) sprites: Vec<Sprite>,
    /// Template used to request font glyph ranges.
    pub(crate) glyphs: Option<String>,
    /// Custom font-face declarations in document order.
    pub(crate) font_faces: Vec<(String, Vec<FontFace>)>,
    /// Layer programs in document order.
    pub(crate) layers: CompiledLayers,
    /// Initial values declared in the style's global state.
    pub(crate) global_state: crate::GlobalState,
}

/// Owned contents of a consumed [`Style`]. Moving the resources avoids
/// copying inline source data. Group indices refer to the original layer order.
#[derive(Debug)]
#[non_exhaustive]
pub struct StyleParts {
    /// Human-readable style name, if declared.
    pub name: Option<String>,
    /// Arbitrary style metadata preserved verbatim, if declared.
    pub metadata: Option<J>,
    /// Default map center as `[longitude, latitude]`.
    pub center: Option<[f64; 2]>,
    /// Default center altitude in meters.
    pub center_altitude: Option<f64>,
    /// Default zoom level.
    pub zoom: Option<f64>,
    /// Default bearing in degrees.
    pub bearing: Option<f64>,
    /// Default pitch in degrees.
    pub pitch: Option<f64>,
    /// Default roll in degrees.
    pub roll: Option<f64>,
    /// Global transition timing defaults, when declared.
    pub transition: Option<Transition>,
    /// Global lighting, including defaults when the section is present.
    pub light: Option<RootProperties<Light>>,
    /// Sky colors and atmospheric blending.
    pub sky: Option<RootProperties<Sky>>,
    /// Raster DEM source name and exaggeration.
    pub terrain: Option<RootProperties<Terrain>>,
    /// Projection name or transition state.
    pub projection: Option<RootProperties<Projection>>,
    /// Source declarations in their original order.
    pub sources: Vec<(String, Source)>,
    /// Sprite atlases declared by this style.
    pub sprites: Vec<Sprite>,
    /// Template used to request font glyph ranges.
    pub glyphs: Option<String>,
    /// Custom font-face declarations in document order.
    pub font_faces: Vec<(String, Vec<FontFace>)>,
    /// Layer programs in document order.
    pub layers: CompiledLayers,
    /// Initial values declared in the style's global state.
    pub global_state: crate::GlobalState,
}

// Compile expressions from borrowed source declarations before moving inline
// GeoJSON data into the document. Validation and assembly share the programs.
fn geojson_options(
    style: &J,
    mut compile: impl FnMut(&str, &J) -> crate::source::GeoJsonOptions,
) -> HashMap<String, crate::source::GeoJsonOptions> {
    style["sources"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, source)| source["type"] == "geojson")
        .map(|(id, source)| (id.clone(), compile(id, source)))
        .collect()
}

struct CompiledStyle {
    geojson: HashMap<String, crate::source::GeoJsonOptions>,
    sections: root::Sections,
    layers: CompiledLayers,
    global_state: crate::GlobalState,
}

impl Style {
    /// Human-readable style name, if declared.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// Arbitrary style metadata preserved verbatim, if declared.
    pub fn metadata(&self) -> Option<&J> {
        self.metadata.as_ref()
    }

    /// Default map center as `[longitude, latitude]`.
    pub fn center(&self) -> Option<[f64; 2]> {
        self.center
    }

    /// Default center altitude in meters.
    pub fn center_altitude(&self) -> Option<f64> {
        self.center_altitude
    }

    /// Default zoom level.
    pub fn zoom(&self) -> Option<f64> {
        self.zoom
    }

    /// Default bearing in degrees, if declared.
    pub fn bearing(&self) -> Option<f64> {
        self.bearing
    }

    /// Default pitch in degrees, if declared.
    pub fn pitch(&self) -> Option<f64> {
        self.pitch
    }

    /// Default roll in degrees, if declared.
    pub fn roll(&self) -> Option<f64> {
        self.roll
    }

    /// Global transition timing defaults, when the `transition` section is present.
    pub fn transition(&self) -> Option<Transition> {
        self.transition
    }

    /// Global lighting, including defaults when the section is present.
    pub fn light(&self) -> Option<&RootProperties<Light>> {
        self.light.as_ref()
    }

    /// Sky colors and atmospheric blending.
    pub fn sky(&self) -> Option<&RootProperties<Sky>> {
        self.sky.as_ref()
    }

    /// Raster DEM source name and exaggeration.
    pub fn terrain(&self) -> Option<&RootProperties<Terrain>> {
        self.terrain.as_ref()
    }

    /// Projection name or transition state.
    pub fn projection(&self) -> Option<&RootProperties<Projection>> {
        self.projection.as_ref()
    }

    /// Source declarations in their original order.
    pub fn sources(&self) -> &[(String, Source)] {
        &self.sources
    }

    /// Sprite atlases declared by this style.
    pub fn sprites(&self) -> &[Sprite] {
        &self.sprites
    }

    /// Template used to request font glyph ranges.
    pub fn glyphs(&self) -> Option<&str> {
        self.glyphs.as_deref()
    }

    /// Custom font-face declarations in document order.
    pub fn font_faces(&self) -> &[(String, Vec<FontFace>)] {
        &self.font_faces
    }

    /// Layer programs in document order.
    pub fn layers(&self) -> &[Layer] {
        &self.layers
    }

    /// Declared defaults. Supply runtime overrides with [`crate::EvalContext::with_global_state`].
    pub fn global_state(&self) -> &crate::GlobalState {
        &self.global_state
    }

    /// Transfer ownership of all resources and layer programs without cloning.
    pub fn into_parts(self) -> StyleParts {
        StyleParts {
            name: self.name,
            metadata: self.metadata,
            center: self.center,
            center_altitude: self.center_altitude,
            zoom: self.zoom,
            bearing: self.bearing,
            pitch: self.pitch,
            roll: self.roll,
            transition: self.transition,
            light: self.light,
            sky: self.sky,
            terrain: self.terrain,
            projection: self.projection,
            sources: self.sources,
            sprites: self.sprites,
            glyphs: self.glyphs,
            font_faces: self.font_faces,
            layers: self.layers,
            global_state: self.global_state,
        }
    }

    /// Compile with defaults for invalid properties and no filter for invalid filters.
    /// Skips validation. Use [`Self::parse`] to reject invalid styles.
    ///
    /// Accepts an owned `serde_json::Value` to move `sources` and `metadata` without
    /// copying large inline GeoJSON documents, or `&serde_json::Value` to keep the input.
    pub fn parse_lenient<'a>(style: impl StyleInput<'a>) -> Style {
        let style = style.into_cow();
        let compiler = LayerCompiler::new(&style);
        let compiled = CompiledStyle {
            geojson: geojson_options(&style, |_, src| crate::source::GeoJsonOptions::from_json(src)),
            sections: root::sections(&style, &compiler.global_state().0, &mut |_, _, _| {}),
            layers: compiler.compile(),
            global_state: compiler.global_state().clone(),
        };
        drop(compiler);
        Self::assemble_cow(style, compiled)
    }

    /// Like [`Self::parse_lenient`], also returning a [`LayerEditor`] sharing the initial
    /// compiled layers when the layer declarations are editable (unique string IDs, valid
    /// types and direct references). Passing an owned value moves `sources` and `metadata`
    /// into the returned [`Style`] without cloning large inline GeoJSON documents.
    pub fn parse_lenient_with_editor<'a>(style: impl StyleInput<'a>) -> (Style, Option<LayerEditor>) {
        let style = style.into_cow();
        let compiler = LayerCompiler::new(&style);
        let geojson = geojson_options(&style, |_, src| crate::source::GeoJsonOptions::from_json(src));
        let sections = root::sections(&style, &compiler.global_state().0, &mut |_, _, _| {});
        let global_state = compiler.global_state().clone();
        let (layers, editor) = LayerEditor::compile_lenient(&style, compiler);
        let compiled = CompiledStyle { geojson, sections, layers, global_state };
        (Self::assemble_cow(style, compiled), editor)
    }

    /// Parse JSON text with a stack-safe nesting check (at most 127 nested containers) and
    /// compile leniently like [`Self::parse_lenient`]. Returns an error only if the input is
    /// malformed JSON or exceeds the nesting limit.
    pub fn parse_lenient_str(json: &str) -> Result<Style, crate::Errors<Diagnostic>> {
        let value = StyleLimits::default().parse_json(json)?;
        Ok(Self::parse_lenient(value))
    }

    /// Parse JSON text with a stack-safe nesting check (at most 127 nested containers) and
    /// compile leniently with an optional [`LayerEditor`] like [`Self::parse_lenient_with_editor`].
    /// Returns an error only if the input is malformed JSON or exceeds the nesting limit.
    pub fn parse_lenient_with_editor_str(
        json: &str,
    ) -> Result<(Style, Option<LayerEditor>), crate::Errors<Diagnostic>> {
        let value = StyleLimits::default().parse_json(json)?;
        Ok(Self::parse_lenient_with_editor(value))
    }

    /// Parse JSON text with a stack-safe nesting check (at most 127 nested containers), then
    /// validate and compile like [`Self::parse`].
    ///
    /// Prefer this over `serde_json::from_str` followed by [`Self::parse`] when ingesting
    /// untrusted style JSON in low-stack environments such as `wasm32`.
    pub fn parse_str(json: &str) -> Result<Style, crate::Errors<Diagnostic>> {
        Self::parse_str_with_limits(json, StyleLimits::default())
    }

    /// Apply input limits before validating and compiling as in [`Self::parse_str`].
    /// Limit the incoming stream separately, before allocating the input string.
    /// These checks do not enforce a time limit or a total memory budget.
    pub fn parse_str_with_limits(json: &str, limits: StyleLimits) -> Result<Style, crate::Errors<Diagnostic>> {
        Self::parse(limits.parse_json(json)?)
    }

    /// Parse JSON text with a stack-safe nesting check (at most 127 nested containers), then
    /// validate and compile with an optional [`LayerEditor`] like [`Self::parse_with_editor`].
    pub fn parse_with_editor_str(json: &str) -> Result<(Style, Option<LayerEditor>), crate::Errors<Diagnostic>> {
        Self::parse_with_editor(StyleLimits::default().parse_json(json)?)
    }

    /// Validate and compile a complete style like [`Self::parse`], also returning a
    /// [`LayerEditor`] sharing the initial compiled layers without recompiling them.
    /// On error, return all diagnostics, including warnings. Warnings alone are accepted.
    ///
    /// Pass an owned `serde_json::Value` to move `sources` and `metadata` into the
    /// compiled style without copying large inline GeoJSON documents. The returned
    /// editor is `None` only when a layer declaration exceeds the editor's JSON nesting
    /// limit outside validated fields.
    pub fn parse_with_editor<'a>(
        style: impl StyleInput<'a>,
    ) -> Result<(Style, Option<LayerEditor>), crate::Errors<Diagnostic>> {
        let style = style.into_cow();
        let (compiled, editor, diagnostics) = validation::check_with_editor(&style);
        if diagnostics.iter().any(|d| d.severity == Severity::Error) {
            return Err(diagnostics.into());
        }
        Ok((Self::assemble_cow(style, compiled), editor))
    }

    /// Validate and compile a complete style using the same checks as [`validate`].
    /// On error, return all diagnostics, including warnings. Warnings alone are accepted.
    ///
    /// Pass an owned `serde_json::Value` to move `sources` and `metadata` into the
    /// compiled style without copying large inline GeoJSON documents (moved collections
    /// keep their spare capacity). Pass `&serde_json::Value` to keep the input for
    /// later edits. Use [`StyleCompiler::compile`] to inspect warnings and reuse
    /// programs across edits.
    #[doc(alias = "compile_style")]
    pub fn parse<'a>(style: impl StyleInput<'a>) -> Result<Style, crate::Errors<Diagnostic>> {
        let style = style.into_cow();
        let (compiled, diagnostics) = validation::check(&style, false);
        if diagnostics.iter().any(|d| d.severity == Severity::Error) {
            return Err(diagnostics.into());
        }
        Ok(Self::assemble_cow(style, compiled))
    }

    fn assemble_cow(style: Cow<'_, J>, compiled: CompiledStyle) -> Style {
        match style {
            Cow::Owned(owned) => Self::assemble_owned(owned, compiled),
            Cow::Borrowed(input) => {
                Self::assemble(input, input.get("sources").cloned(), input.get("metadata").cloned(), compiled)
            }
        }
    }

    fn assemble_owned(mut style: J, compiled: CompiledStyle) -> Style {
        let sources = style.get_mut("sources").map(J::take);
        let metadata = style.get_mut("metadata").map(J::take);
        Self::assemble(&style, sources, metadata, compiled)
    }

    fn assemble(style: &J, sources: Option<J>, metadata: Option<J>, mut compiled: CompiledStyle) -> Style {
        let sources = match sources {
            Some(J::Object(o)) => o
                .into_iter()
                .map(|(id, src)| {
                    let source = Source::assemble(src, compiled.geojson.remove(&id));
                    (id, source)
                })
                .collect(),
            _ => Vec::new(),
        };
        let finite = |key: &str| style.get(key).and_then(J::as_f64).filter(|n| n.is_finite());
        let center = style.get("center").and_then(J::as_array).and_then(|pair| {
            let [lon, lat] = pair.as_slice() else { return None };
            Some([lon.as_f64().filter(|n| n.is_finite())?, lat.as_f64().filter(|n| n.is_finite())?])
        });
        let root::Sections { light, sky, terrain, projection } = compiled.sections;
        Style {
            name: style.get("name").and_then(J::as_str).map(String::from),
            metadata,
            center,
            center_altitude: finite("centerAltitude"),
            zoom: finite("zoom"),
            bearing: finite("bearing"),
            pitch: finite("pitch"),
            roll: finite("roll"),
            transition: style.get("transition").and_then(Transition::parse),
            light,
            sky,
            terrain,
            projection,
            sources,
            sprites: Sprite::parse_list(&style["sprite"]),
            glyphs: style["glyphs"].as_str().map(String::from),
            font_faces: FontFace::parse_map(&style["font-faces"]),
            layers: compiled.layers,
            global_state: compiled.global_state,
        }
    }
}

/// Global transition timing defaults declared under `$root["transition"]`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct Transition {
    /// Transition duration in milliseconds (default `300`).
    pub duration: f64,
    /// Transition delay in milliseconds (default `0`).
    pub delay: f64,
}

impl Default for Transition {
    fn default() -> Self {
        Self { duration: 300.0, delay: 0.0 }
    }
}

impl Transition {
    fn parse(value: &J) -> Option<Self> {
        PaintTransition::parse(value).map(|t| t.resolve(None))
    }

    #[cfg(feature = "archive")]
    fn is_valid(self) -> bool {
        self.duration.is_finite() && self.duration >= 0.0 && self.delay.is_finite() && self.delay >= 0.0
    }
}

/// Partial transition timing override declared on a layer paint property (`<property>-transition`).
/// Missing fields inherit from the style's root [`Transition`] (or [`Transition::default`]).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct PaintTransition {
    /// Override duration in milliseconds, if specified and valid (non-negative finite).
    pub duration: Option<f64>,
    /// Override delay in milliseconds, if specified and valid (non-negative finite).
    pub delay: Option<f64>,
}

impl PaintTransition {
    pub(super) fn parse(value: &J) -> Option<Self> {
        let obj = value.as_object()?;
        let non_neg = |key: &str| obj.get(key).and_then(J::as_f64).filter(|n| n.is_finite() && *n >= 0.0);
        Some(Self { duration: non_neg("duration"), delay: non_neg("delay") })
    }

    /// Resolve missing fields against the style's root transition defaults
    /// (falling back to [`Transition::default`] when `base` is `None`).
    pub fn resolve(self, base: impl Into<Option<Transition>>) -> Transition {
        let base = base.into().unwrap_or_default();
        Transition { duration: self.duration.unwrap_or(base.duration), delay: self.delay.unwrap_or(base.delay) }
    }

    #[cfg(feature = "archive")]
    fn is_valid(self) -> bool {
        self.duration.is_none_or(|n| n.is_finite() && n >= 0.0) && self.delay.is_none_or(|n| n.is_finite() && n >= 0.0)
    }
}

/// One font source declared under `$root["font-faces"]`.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FontFace {
    /// URL pointing to the font file.
    pub url: String,
    /// Optional Unicode code-point ranges (e.g. `"U+0000-00FF"`).
    pub unicode_range: Vec<String>,
}

impl FontFace {
    fn parse_map(value: &J) -> Vec<(String, Vec<Self>)> {
        value
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(name, faces)| {
                let entries = match faces {
                    J::String(url) => vec![Self { url: url.clone(), unicode_range: Vec::new() }],
                    J::Array(list) => list
                        .iter()
                        .filter_map(|face| {
                            let url = face.get("url")?.as_str()?.into();
                            let unicode_range = face
                                .get("unicode-range")
                                .and_then(J::as_array)
                                .into_iter()
                                .flatten()
                                .filter_map(|r| r.as_str().map(String::from))
                                .collect();
                            Some(Self { url, unicode_range })
                        })
                        .collect(),
                    _ => return None,
                };
                Some((name.clone(), entries))
            })
            .collect()
    }
}

/// Base URL and identifier for a sprite atlas. A bare URL declares the default atlas.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Sprite {
    /// Atlas identifier used to qualify image names.
    pub id: String,
    /// Sprite base URL without a file extension.
    pub url: String,
}

impl Sprite {
    fn parse_list(sprite: &J) -> Vec<Sprite> {
        match sprite {
            J::String(url) => vec![Sprite { id: "default".into(), url: url.clone() }],
            J::Array(a) => a
                .iter()
                .filter_map(|s| Some(Sprite { id: s["id"].as_str()?.into(), url: s["url"].as_str()?.into() }))
                .collect(),
            _ => vec![],
        }
    }
}

/// Compiled layer declaration after reference resolution.
///
/// ```compile_fail
/// fn change_filter(layer: &mut ml_style_vm::style::Layer) {
///     layer.filter = None;
/// }
/// ```
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Layer {
    pub(crate) data: Arc<LayerData>,
    pub(crate) layout_group_index: usize,
    pub(crate) layout_zoom_group_index: usize,
}

#[derive(Debug)]
pub(crate) struct LayerData {
    pub(crate) id: String,
    /// Layer kind, including names outside the built-in property table.
    pub(crate) ty: LayerType,
    pub(crate) source: Option<String>,
    pub(crate) source_layer: Option<String>,
    /// Inclusive lower zoom and exclusive upper zoom. Missing limits are unbounded.
    pub(crate) min_zoom: f64,
    pub(crate) max_zoom: f64,
    /// `None` when missing or invalid; [`crate::compile_filter`] tells why it is invalid.
    pub(crate) filter: Option<Arc<Expression>>,
    pub(crate) layout: PropertyMap<Layout>,
    pub(crate) paint: PropertyMap<Paint>,
    pub(crate) paint_transitions: alloc::boxed::Box<[(String, PaintTransition)]>,
    /// Whether evaluation requires the coordinates of the current feature.
    pub(crate) needs_geometry: bool,
    /// A filter or property failed to compile, or the layer type lacks a reference table.
    /// Static analysis cannot rule out additional feature property reads in this case.
    pub(crate) has_uncompiled_inputs: bool,
}

impl Layer {
    /// Unique identifier from the style declaration.
    pub fn id(&self) -> &str {
        &self.data.id
    }

    /// Layer kind, including names outside the built-in property table.
    pub fn layer_type(&self) -> &LayerType {
        &self.data.ty
    }

    /// Source identifier, if present.
    pub fn source(&self) -> Option<&str> {
        self.data.source.as_deref()
    }

    /// Source layer within a vector tile.
    pub fn source_layer(&self) -> Option<&str> {
        self.data.source_layer.as_deref()
    }

    /// Inclusive lower zoom bound.
    pub fn min_zoom(&self) -> f64 {
        self.data.min_zoom
    }

    /// Exclusive upper zoom bound.
    pub fn max_zoom(&self) -> f64 {
        self.data.max_zoom
    }

    /// `None` when missing or invalid; [`crate::compile_filter`] tells why it is invalid.
    pub fn filter(&self) -> Option<&Arc<Expression>> {
        self.data.filter.as_ref()
    }

    /// Layout values and their declaration status.
    pub fn layout_properties(&self) -> &PropertyMap<Layout> {
        &self.data.layout
    }

    /// Paint values and their declaration status.
    pub fn paint_properties(&self) -> &PropertyMap<Paint> {
        &self.data.paint
    }

    /// Partial transition override declared for a paint property (for example `Paint::FillColor`
    /// for `fill-color-transition`), or `None` if absent or invalid.
    pub fn paint_transition<'n>(&self, name: impl PropertyName<'n, Paint>) -> Option<PaintTransition> {
        let key = match name.resolve() {
            Ok(key) => key.name(),
            Err(raw) => raw,
        };
        self.data
            .paint_transitions
            .binary_search_by(|(k, _)| k.as_str().cmp(key))
            .ok()
            .map(|i| self.data.paint_transitions[i].1)
    }

    /// Declared paint transition overrides on this layer, sorted by base paint property name.
    pub fn paint_transitions(&self) -> impl ExactSizeIterator<Item = (&str, PaintTransition)> {
        self.data.paint_transitions.iter().map(|(k, v)| (k.as_str(), *v))
    }

    /// Whether evaluation requires the coordinates of the current feature.
    pub fn needs_geometry(&self) -> bool {
        self.data.needs_geometry
    }

    /// A filter or property failed to compile, or the layer type lacks a reference table.
    /// Static analysis cannot rule out additional feature property reads in this case.
    pub fn has_uncompiled_inputs(&self) -> bool {
        self.data.has_uncompiled_inputs
    }

    /// Index of the first matching layout in the original compiled layer order.
    pub fn layout_group_index(&self) -> usize {
        self.layout_group_index
    }

    /// Index of the first matching layout and zoom range in the original compiled layer order.
    pub fn layout_zoom_group_index(&self) -> usize {
        self.layout_zoom_group_index
    }

    /// Look up a paint property, including its default.
    ///
    /// # Panics
    /// Panics if the property is unavailable. For dynamic keys, call
    /// [`PropertyMap::get`] on [`Self::paint_properties`] instead.
    pub fn paint<'n>(&self, name: impl PropertyName<'n, Paint>) -> &PropertyValue {
        &self.data.paint[name]
    }

    /// Look up a layout property, including its default.
    ///
    /// # Panics
    /// Panics if the property is unavailable. For dynamic keys, call
    /// [`PropertyMap::get`] on [`Self::layout_properties`] instead.
    pub fn layout<'n>(&self, name: impl PropertyName<'n, Layout>) -> &PropertyValue {
        &self.data.layout[name]
    }

    /// Check the layer's zoom limits and evaluated visibility setting.
    /// Context state overrides the declared defaults.
    pub fn is_hidden(&self, ctx: &crate::EvalContext) -> bool {
        let zoom = ctx.environment.globals.zoom;
        if zoom < self.data.min_zoom || zoom >= self.data.max_zoom {
            return true;
        }
        let Some(visibility) = self.data.layout.get(Layout::Visibility) else { return false };
        matches!(visibility.evaluate(ctx), Value::String(s) if values::Visibility::parse(&s) == Some(values::Visibility::None))
    }
}

pub(crate) trait Builtin: Key {
    const KIND: &'static str;
    const IDS: &'static [&'static [u8]];
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Reader, Result, Wire, Writer};
    record!(Style {
        name,
        metadata,
        center,
        center_altitude,
        zoom,
        bearing,
        pitch,
        roll,
        transition,
        light,
        sky,
        terrain,
        projection,
        sources,
        sprites,
        glyphs,
        font_faces,
        layers,
        global_state
    });

    record!(Transition { duration, delay });
    record!(PaintTransition { duration, delay });
    record!(FontFace { url, unicode_range });
    record!(Sprite { id, url });

    record!(LayerData {
        id,
        ty,
        source,
        source_layer,
        min_zoom,
        max_zoom,
        filter,
        layout,
        paint,
        paint_transitions,
        needs_geometry,
        has_uncompiled_inputs
    });

    impl Wire for Arc<LayerData> {
        fn put(&self, w: &mut Writer) -> Result<()> {
            self.as_ref().put(w)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            Ok(Arc::new(LayerData::get(r)?))
        }
    }

    record!(Layer { data, layout_group_index, layout_zoom_group_index });

    impl Style {
        pub(crate) fn valid(&self) -> bool {
            self.transition.is_none_or(Transition::is_valid)
                && self.layers.iter().enumerate().all(|(i, l)| {
                    let ty = l.data.ty.index();
                    let transitions_valid = l.data.paint_transitions.iter().all(|(_, t)| t.is_valid())
                        && l.data.paint_transitions.windows(2).all(|w| w[0].0 < w[1].0);
                    l.layout_group_index <= i
                        && l.layout_zoom_group_index <= i
                        && l.data.layout.valid(ty)
                        && l.data.paint.valid(ty)
                        && transitions_valid
                })
        }
    }
    impl Wire for CompiledLayers {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.0.len())?;
            for l in &self.0 {
                w.put(l)?
            }
            Ok(())
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let n = r.count::<Layer>()?;
            let mut v = Vec::new();
            for _ in 0..n {
                v.push(r.get()?)
            }
            Ok(Self(v))
        }
    }
    impl Wire for LayerType {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.name().to_owned())
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            Ok(Self::parse(&r.get::<String>()?))
        }
    }
}

// Share a compact heapsort for infrequent paint metadata updates. Specializing
// the standard sort for each record shape adds several KiB to Wasm.
fn sort_paint_entries<T>(slice: &mut [T], less: impl Fn(&T, &T) -> bool) {
    fn sift_down<T>(slice: &mut [T], mut root: usize, end: usize, less: &impl Fn(&T, &T) -> bool) {
        while let Some(mut child) = root.checked_mul(2).and_then(|c| c.checked_add(1)).filter(|&c| c < end) {
            if child + 1 < end && less(&slice[child], &slice[child + 1]) {
                child += 1;
            }
            if !less(&slice[root], &slice[child]) {
                return;
            }
            slice.swap(root, child);
            root = child;
        }
    }
    let len = slice.len();
    for start in (0..len / 2).rev() {
        sift_down(slice, start, len, &less);
    }
    for end in (1..len).rev() {
        slice.swap(0, end);
        sift_down(slice, 0, end, &less);
    }
}
