use super::validation::{Diagnostic, DiagnosticCode, Severity};
use super::{
    CompiledLayers, Declared, Layer, LayerRefs, LayerType, Layout, Paint,
    compatibility::LayerInput,
    edits::Touched,
    programs::{Declaration, ExpressionState, Prehashed, Programs, Syntax, compile_properties},
};
use crate::{GlobalState, ParseError, PropertyValue, Value, filter::compile_filter_with_state, hash::HashMap};
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::Value as J;

impl Layer {
    /// Create a layer for the given source with all properties supplied by the built-in defaults.
    pub(super) fn with_defaults(id: &str, ty: LayerType, source: &str) -> Layer {
        let state = Arc::default();
        let (mut layer, _) = compile_layer_as(
            None,
            ExpressionState::Shared(&state),
            LayerInput::new(&J::Null, None),
            ty,
            None,
            &mut Programs::default(),
            &mut |_, _| {},
        );
        let data = Arc::get_mut(&mut layer.data).unwrap();
        data.id = id.to_string();
        data.source = Some(source.to_string());
        layer
    }
}

pub struct LayerCompiler<'a> {
    spec: Option<&'a J>,
    layers: &'a [J],
    /// Every layer stays within the nesting limit, so its parts need no further checks.
    /// Otherwise each declaration is checked on its own, to report the one that is too deep.
    pub(super) bounded: bool,
    pub(super) parents: LayerRefs<'a>,
    state: GlobalState,
    separate_state: Option<J>,
}

impl<'a> LayerCompiler<'a> {
    /// Borrow layer definitions and use the built-in property reference.
    pub fn new(style: &'a J) -> Self {
        Self::build(style, None)
    }

    /// Read property declarations from the supplied MapLibre v8 layout and paint sections.
    /// Expressions still use this crate's operator and value implementations.
    #[cfg(test)]
    pub(crate) fn with_spec(style: &'a J, spec: &'a J) -> Self {
        Self::build(style, Some(spec))
    }

    fn build(style: &'a J, spec: Option<&'a J>) -> Self {
        let layers = style["layers"].as_array().map(Vec::as_slice).unwrap_or_default();
        let parents = LayerRefs::new(layers);
        let state = GlobalState(Arc::new(crate::GlobalState::defaults(&style["state"])));
        let bounded = layers.iter().all(|layer| crate::fits_depth(layer, 1));
        Self { spec, layers, bounded, parents, ..Self::with_defaults(state) }
    }

    pub(super) fn with_defaults(state: GlobalState) -> Self {
        // Array and object equality uses identity. Preserve independent objects across
        // expressions, while sharing the common case of scalar-only state (including empty).
        let separate_state = state
            .0
            .values()
            .any(|v| matches!(v, Value::Array(_) | Value::Object(_)))
            .then(|| J::Object(state.0.iter().map(|(key, value)| (key.to_string(), value.to_json())).collect()));
        Self { spec: None, layers: &[], bounded: false, parents: LayerRefs::default(), state, separate_state }
    }

    /// The initial values declared by the style.
    pub fn global_state(&self) -> &GlobalState {
        &self.state
    }

    fn expression_state(&self) -> ExpressionState<'_> {
        match &self.separate_state {
            Some(state) => ExpressionState::Separate(state),
            None => ExpressionState::Shared(&self.state.0),
        }
    }

    pub(super) fn compile_for_editor(&self) -> (CompiledLayers, Vec<Uncompiled>) {
        let mut uncompiled = Vec::with_capacity(self.layers.len());
        let layers = self.compile_layers(None, &mut |_, _, _| {}, |_, _, _, _, errors| uncompiled.push(errors));
        (CompiledLayers(layers), uncompiled)
    }

    // Keep the already parsed state defaults without borrowing the initial document.
    pub(super) fn into_edit_context(self) -> LayerCompiler<'static> {
        LayerCompiler {
            spec: None,
            layers: &[],
            bounded: false,
            parents: LayerRefs::default(),
            state: self.state,
            separate_state: self.separate_state,
        }
    }

    pub(super) fn compile_insert<'b>(
        &self,
        raw: &'b J,
        programs: &mut Programs<'b>,
        report: Report<'_>,
    ) -> (Layer, Uncompiled) {
        let ty = LayerType::parse(raw["type"].as_str().expect("checked on insertion"));
        compile_layer_as(None, self.expression_state(), LayerInput::new(raw, None), ty, None, programs, report)
    }

    pub(super) fn compile_edit<'b>(
        &self,
        raw: &'b J,
        previous: Previous<'_>,
        programs: &mut Programs<'b>,
        report: Report<'_>,
    ) -> (Layer, Uncompiled) {
        compile_layer_as(
            None,
            self.expression_state(),
            LayerInput::new(raw, None),
            previous.old.data.ty.clone(),
            Some(previous),
            programs,
            report,
        )
    }

    /// Return compiled layers in their original order, omitting entries without a layer type.
    /// [`Layer::layout_group_index`] and [`Layer::layout_zoom_group_index`] index the returned collection after omissions.
    /// Consume the collection in order to preserve these indices.
    pub fn compile(&self) -> CompiledLayers {
        CompiledLayers(self.compile_layers(None, &mut |_, _, _| {}, |_, _, _, _, _| {}))
    }

    /// Keep the original programs and prepare additional paint expressions for
    /// features passing each layer's filter. Recompile after editing the style.
    /// Custom property references use the original programs throughout.
    /// Sharing indices refer to the returned collection, as in [`Self::compile`].
    #[cfg(test)]
    pub fn compile_filtered(&self) -> Vec<super::FilteredLayer> {
        let mut plans = super::filtered::Specializations::default();
        let layers = self.compile_layers(None, &mut |_, _, _| {}, |_, i, layer, paint, _| {
            if self.spec.is_none() {
                plans.collect(i, layer, paint);
            }
        });
        plans.compile(layers)
    }

    /// The layers, as [`compile`](Self::compile) returns them, and the problems compiling them:
    /// layers skipped for lack of a `type`, filter and property expressions that do not
    /// compile, values that do not convert to the property type, and properties missing from
    /// the layer type's property table. Properties of layer types missing from the table are
    /// not compiled, so not reported either.
    ///
    /// Each error has code [`DiagnosticCode::Compilation`] and a document-relative path
    /// such as `layers[2].filter`, matching [`validate`](super::validate).
    /// Locations refer to the layer receiving the value, including values inherited through
    /// `ref`. This reports what compilation meets and does not validate the full style
    /// document.
    pub fn compile_with_diagnostics(&self) -> (CompiledLayers, Vec<Diagnostic>) {
        self.compile_cached(None, |_| {})
    }

    pub(super) fn compile_cached(
        &self,
        reuse: Option<super::incremental::Reuse<'a>>,
        mut record_source: impl FnMut(usize),
    ) -> (CompiledLayers, Vec<Diagnostic>) {
        let mut diagnostics = Vec::new();
        let layers = self.compile_layers(
            reuse,
            &mut |layer_index, path, message| {
                diagnostics.push(Diagnostic {
                    severity: Severity::Error,
                    code: DiagnosticCode::Compilation,
                    path: format!("layers[{layer_index}].{path}"),
                    message,
                });
            },
            |source, _, _, _, _| record_source(source),
        );
        (CompiledLayers(layers), diagnostics)
    }

    /// The problems [`compile_with_diagnostics`](Self::compile_with_diagnostics) reports.
    #[cfg(test)]
    pub fn layer_diagnostics(&self) -> Vec<Diagnostic> {
        self.compile_with_diagnostics().1
    }

    fn compile_layers(
        &self,
        reuse: Option<super::incremental::Reuse<'a>>,
        report: &mut dyn FnMut(usize, String, String),
        mut finish: impl FnMut(usize, usize, &Layer, &J, Uncompiled),
    ) -> Vec<Layer> {
        let mut layers = Vec::with_capacity(self.layers.len());
        let mut groups = LayoutGroups::default();
        let mut programs = Programs::default();
        programs.reuse = reuse;
        programs.bounded = self.bounded;
        for (index, definition) in self.layers.iter().enumerate() {
            let parent = self.parents.parent(definition);
            let input = LayerInput::new(definition, parent);
            let Some(name) = input.ty.and_then(J::as_str) else {
                report(index, "type".into(), "Expected a string layer type. The layer is skipped.".into());
                continue;
            };
            let ty = LayerType::parse(name);
            let mut report = |target: Target, error: ParseError| {
                report(index, format!("{target}{}", error.path), error.message);
            };
            let (mut layer, errors) = if let Some(data) =
                programs.reuse.as_mut().and_then(|r| r.layer(definition, parent))
            {
                // Incremental compilation retains only complete layers.
                (Layer { data, layout_group_index: 0, layout_zoom_group_index: 0 }, Uncompiled::default())
            } else {
                let compiled =
                    compile_layer_as(self.spec, self.expression_state(), input, ty, None, &mut programs, &mut report);
                if let Some(reuse) = &mut programs.reuse {
                    reuse.remember(definition, parent, &compiled.0, self.bounded);
                }
                compiled
            };
            groups.assign(layers.len(), input, &mut layer, self.bounded);
            finish(index, layers.len(), &layer, input.paint, errors);
            layers.push(layer);
        }
        layers
    }
}

/// Full and partial compilations use the same equality and original layer order.
#[derive(Default)]
pub(super) struct LayoutGroups<'a> {
    layouts: HashMap<Prehashed<LayoutKey<'a, 5>>, usize>,
    zooms: HashMap<(usize, ZoomKey<'a>), usize>,
}

impl<'a> LayoutGroups<'a> {
    /// `bounded` is whether the caller has checked the depth of the layer.
    pub(super) fn assign(&mut self, index: usize, input: LayerInput<'a>, layer: &mut Layer, bounded: bool) {
        let layout = input.layout_key();
        let zoom = input.zoom_key();
        // Never hash an over-depth declaration, even when it fell back to a default.
        let fits = |value: &J| match value.as_object() {
            Some(fields) => fields.values().all(|v| crate::fits_depth(v, 0)),
            None => crate::fits_depth(value, 0),
        };
        if bounded || layout.iter().chain(&zoom).flatten().copied().all(fits) {
            let key = Prehashed::new(LayoutKey(layout));
            layer.layout_group_index = *self.layouts.entry(key).or_insert(index);
            layer.layout_zoom_group_index =
                *self.zooms.entry((layer.layout_group_index, ZoomKey(zoom))).or_insert(index);
        } else {
            layer.layout_group_index = index;
            layer.layout_zoom_group_index = index;
        }
    }

    // Candidate lookup only. assign() always checks exact syntax, even on collisions.
    pub(super) fn fingerprint(input: LayerInput<'_>) -> u64 {
        use core::hash::BuildHasher;
        crate::hash::KeyState::default().hash_one(LayoutKey(input.layout_key()))
    }
}

// Keep the declaration separate from the expression-relative error path so
// partial compilation can select diagnostics before formatting them.
#[derive(Clone, Copy)]
pub(super) enum Target<'a> {
    Filter,
    Layout(&'a str),
    Paint(&'a str),
}

impl core::fmt::Display for Target<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Filter => f.write_str("filter"),
            Self::Layout(name) => write!(f, "layout[{name:?}]"),
            Self::Paint(name) => write!(f, "paint[{name:?}]"),
        }
    }
}

type Report<'r> = &'r mut dyn FnMut(Target<'_>, ParseError);

#[derive(Clone, Copy, Default)]
pub(super) struct Uncompiled {
    filter: bool,
    layout: bool,
    paint: bool,
}

pub(super) struct Previous<'a> {
    pub(super) old: &'a Layer,
    pub(super) touched: &'a Touched,
    pub(super) uncompiled: Uncompiled,
    pub(super) changed_defaults: &'a [String],
}

impl Previous<'_> {
    fn reusable_paint(&self, slot: usize, name: &str) -> Option<(&PropertyValue, Option<Declared>)> {
        // Failure state is recorded per section. Revisit all declarations
        // when editing a section that previously used a lenient fallback.
        if self.uncompiled.paint || self.touched.paint.contains(name) {
            return None;
        }
        let (value, declared) = self.old.data.paint.slot(slot)?;
        if self.touched.rebind_paint
            && value.as_expression().is_some_and(|expr| expr.reads_changed_default(self.changed_defaults))
        {
            return None;
        }
        Some((value, declared))
    }
}

// Keep JSON equality for zooms (including signed zero), but share the
// layout hash to avoid linking serde_json's key sort for object values.
#[derive(PartialEq, Eq)]
struct ZoomKey<'a>([Option<&'a J>; 2]);

impl core::hash::Hash for ZoomKey<'_> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        core::hash::Hash::hash(&LayoutKey(self.0), state);
    }
}

#[derive(Eq)]
struct LayoutKey<'a, const N: usize>([Option<&'a J>; N]);

impl<const N: usize> PartialEq for LayoutKey<'_, N> {
    fn eq(&self, other: &Self) -> bool {
        // The layout declaration order is immaterial. Inside each property and
        // the filter, expressions can observe object order and the sign of zero.
        self.0.iter().zip(&other.0).all(|(&a, &b)| match (a, b) {
            (Some(J::Object(a)), Some(J::Object(b))) => {
                a.len() == b.len() && a.iter().all(|(key, value)| b.get(key).map(Syntax) == Some(Syntax(value)))
            }
            _ => a.map(Syntax) == b.map(Syntax),
        })
    }
}

impl<const N: usize> core::hash::Hash for LayoutKey<'_, N> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        for value in self.0 {
            match value {
                Some(value) => crate::hash::hash_json(value, state),
                None => state.write_u8(7),
            }
        }
    }
}

pub(super) fn accepts_filter(ty: &LayerType, filter: &crate::Expression) -> bool {
    *ty == LayerType::Symbol || !filter.dependencies().intersects(crate::Dependencies::CAMERA_FILTER_INPUTS)
}

fn compile_filter<'a>(
    filter: Option<&'a J>,
    state: ExpressionState<'_>,
    ty: &LayerType,
    programs: &mut Programs<'a>,
    report: Report<'_>,
) -> Option<Arc<crate::Expression>> {
    filter.filter(|f| !f.is_null()).and_then(|f| {
        programs
            .get(Declaration::Filter, f, || Ok(state.apply(compile_filter_with_state(f, None)?)))
            .and_then(|e| {
                if !accepts_filter(ty, &e) {
                    return Err(vec![ParseError { path: String::new(), message: crate::CAMERA_FILTER_ERROR.into() }]);
                }
                Ok(e)
            })
            .map_err(|errors| {
                for error in errors {
                    report(Target::Filter, error);
                }
            })
            .ok()
    })
}

/// Resolve a layer's defaults and declarations using the chosen property reference.
fn compile_layer_as<'a>(
    spec: Option<&'a J>,
    state: ExpressionState<'_>,
    layer: LayerInput<'a>,
    ty: LayerType,
    previous: Option<Previous<'_>>,
    programs: &mut Programs<'a>,
    report: Report<'_>,
) -> (Layer, Uncompiled) {
    let missing_reference = match spec {
        None => ty.index().is_none(),
        Some(spec) => [("layout", layer.layout), ("paint", Some(layer.paint))].iter().any(|(kind, given)| {
            given.is_some_and(|v| v.as_object().is_some_and(|o| !o.is_empty()))
                && !spec[format!("{kind}_{}", ty.name())].is_object()
        }),
    };
    // Reuse the program and its failure status together. A rebuilt section
    // reports all failures, including those on untouched declarations.
    let mut errors = Uncompiled::default();
    let filter = if let Some(prev) = previous.as_ref().filter(|p| !p.touched.filter && !p.touched.rebind_filter) {
        errors.filter = prev.uncompiled.filter;
        prev.old.data.filter.clone()
    } else {
        compile_filter(layer.filter, state, &ty, programs, &mut |target, error| {
            errors.filter = true;
            report(target, error);
        })
    };
    let layout =
        if let Some(prev) = previous.as_ref().filter(|p| p.touched.layout.is_empty() && !p.touched.rebind_layout) {
            errors.layout = prev.uncompiled.layout;
            prev.old.data.layout.clone_map()
        } else {
            compile_properties::<Layout>(
                spec,
                state,
                layer.layout.unwrap_or(&J::Null),
                &ty,
                programs,
                |_, _| None,
                &mut |name, error| {
                    errors.layout = true;
                    report(Target::Layout(name), error);
                },
            )
        };
    let (paint, paint_transitions) =
        if let Some(prev) = previous.as_ref().filter(|p| p.touched.paint.is_empty() && !p.touched.rebind_paint) {
            errors.paint = prev.uncompiled.paint;
            (prev.old.data.paint.clone_map(), prev.old.data.paint_transitions.clone())
        } else {
            let paint = compile_properties::<Paint>(
                spec,
                state,
                layer.paint,
                &ty,
                programs,
                |slot, name| previous.as_ref()?.reusable_paint(slot, name),
                &mut |name, error| {
                    errors.paint = true;
                    report(Target::Paint(name), error);
                },
            );
            let paint_transitions = compile_paint_transitions(spec, layer.paint, &ty);
            (paint, paint_transitions)
        };
    let has_uncompiled_inputs = missing_reference || errors.filter || errors.layout || errors.paint;
    let needs_geometry = filter.as_ref().is_some_and(|f| f.needs_geometry())
        || layout.values().chain(paint.values()).any(PropertyValue::needs_geometry);
    let compiled = Layer {
        data: Arc::new(super::LayerData {
            id: layer.id.as_str().unwrap_or("").to_string(),
            ty,
            source: layer.source.and_then(J::as_str).map(String::from),
            source_layer: layer.source_layer.and_then(J::as_str).map(String::from),
            min_zoom: layer.minzoom.and_then(J::as_f64).unwrap_or(f64::NEG_INFINITY),
            max_zoom: layer.maxzoom.and_then(J::as_f64).unwrap_or(f64::INFINITY),
            filter,
            layout,
            paint,
            paint_transitions,
            needs_geometry,
            has_uncompiled_inputs,
        }),
        layout_group_index: 0,
        layout_zoom_group_index: 0,
    };
    (compiled, errors)
}

fn compile_paint_transitions(
    spec: Option<&J>,
    paint: &J,
    ty: &LayerType,
) -> alloc::boxed::Box<[(String, super::PaintTransition)]> {
    let Some(entries) = paint.as_object() else { return alloc::boxed::Box::default() };
    let custom_props = spec.and_then(|s| s.get(format!("paint_{}", ty.name()))).and_then(J::as_object);
    let mut out = Vec::new();
    for (name, value) in entries {
        let Some(base) = name.strip_suffix("-transition") else { continue };
        let allowed = match spec {
            Some(_) => custom_props.and_then(|p| p.get(base)).is_some_and(|p| p["transition"] == true),
            None => super::validation::paint_transition(ty.name(), name),
        };
        if allowed && let Some(transition) = super::PaintTransition::parse(value) {
            out.push((base.to_string(), transition));
        }
    }
    sort_transitions(&mut out);
    out.into_boxed_slice()
}

fn sort_transitions(slice: &mut [(String, super::PaintTransition)]) {
    super::sort_paint_entries(slice, |a, b| a.0 < b.0);
}

#[cfg(test)]
mod transition_sort_tests {
    use super::*;
    use crate::style::PaintTransition;

    #[test]
    fn sort_transitions_orders_names_across_heap_branches() {
        let t = PaintTransition { duration: Some(100.0), delay: None };
        let mut items: Vec<_> = ["line-width", "line-color", "line-opacity", "line-blur", "line-gap-width"]
            .into_iter()
            .map(|k| (k.into(), t))
            .collect();
        sort_transitions(&mut items);
        let names: Vec<_> = items.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(names, ["line-blur", "line-color", "line-gap-width", "line-opacity", "line-width"]);
    }
}

#[cfg(test)]
#[path = "custom_reference_tests.rs"]
mod custom_reference_tests;
