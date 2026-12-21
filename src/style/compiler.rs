use super::validation::{Diagnostic, DiagnosticCode, Severity};
use super::{
    CompiledLayers, Layer, LayerRefs, LayerType, Layout, Paint,
    compatibility::LayerInput,
    programs::{Declaration, ExpressionState, Prehashed, Programs, Syntax, compile_properties},
};
use crate::{GlobalState, ParseError, PropValue, Value, filter::compile_filter_with_state, hash::HashMap};
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::Value as J;

impl Layer {
    /// Create a layer for the given source with all properties supplied by the built-in defaults.
    pub(super) fn with_defaults(id: &str, ty: LayerType, source: &str) -> Layer {
        let state = Arc::default();
        let mut layer = compile_layer_as(
            None,
            ExpressionState::Shared(&state),
            LayerInput::new(&J::Null, None),
            ty,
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
        let state = crate::GlobalState::defaults(&style["state"]);
        // Array and object equality uses identity. Preserve independent objects across
        // expressions, while sharing the common case of scalar-only state (including empty).
        let separate_state = state
            .values()
            .any(|v| matches!(v, Value::Array(_) | Value::Object(_)))
            .then(|| J::Object(state.iter().map(|(key, value)| (key.to_string(), value.to_json())).collect()));
        Self { spec, layers, parents, state: GlobalState(Arc::new(state)), separate_state }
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

    pub(super) fn compile_for_editor(&self) -> (CompiledLayers, Vec<u8>) {
        let mut uncompiled = vec![0u8; self.layers.len()];
        let layers = self.compile_reporting(&mut |index, path, _| {
            uncompiled[index] |= if path.starts_with("paint") {
                UNCOMPILED_PAINT
            } else if path.starts_with("filter") {
                UNCOMPILED_FILTER
            } else {
                UNCOMPILED_LAYOUT
            };
        });
        (CompiledLayers(layers), uncompiled)
    }

    // Keep the already parsed state defaults without borrowing the initial document.
    pub(super) fn into_edit_context(self) -> LayerCompiler<'static> {
        LayerCompiler {
            spec: None,
            layers: &[],
            parents: LayerRefs::default(),
            state: self.state,
            separate_state: self.separate_state,
        }
    }

    pub(super) fn compile_edit<'b>(
        &self,
        raw: &'b J,
        old: &Layer,
        touched: &super::edits::Touched,
        mut uncompiled: u8,
        programs: &mut Programs<'b>,
        report: Report<'_>,
    ) -> (Layer, u8) {
        let input = LayerInput::new(raw, None);
        let ty = old.data.ty.clone();
        let state = self.expression_state();
        let filter = if touched.filter {
            uncompiled &= !UNCOMPILED_FILTER;
            compile_filter(input.filter, state, &ty, programs, &mut |path, message| {
                uncompiled |= UNCOMPILED_FILTER;
                report(path, message);
            })
        } else {
            old.data.filter.clone()
        };
        let layout = if !touched.layout.is_empty() {
            uncompiled &= !UNCOMPILED_LAYOUT;
            compile_properties::<Layout>(
                None,
                state,
                input.layout.unwrap_or(&J::Null),
                &ty,
                programs,
                &mut |path, message| {
                    uncompiled |= UNCOMPILED_LAYOUT;
                    report(path, message);
                },
            )
        } else {
            old.data.layout.clone_map()
        };
        let paint = if !touched.paint.is_empty() && uncompiled & UNCOMPILED_PAINT != 0 {
            // A lenient initial compile may have fallen back on several declarations.
            // Recheck them to clear the flag only when the last one has been repaired.
            uncompiled &= !UNCOMPILED_PAINT;
            compile_properties::<Paint>(None, state, input.paint, &ty, programs, &mut |path, message| {
                uncompiled |= UNCOMPILED_PAINT;
                report(path, message);
            })
        } else {
            let mut paint = old.data.paint.clone_map();
            for key in &touched.paint {
                super::programs::edit_paint(&mut paint, &ty, key, input.paint.get(key), state, programs, report);
            }
            paint
        };
        let needs_geometry = filter.as_ref().is_some_and(|f| f.needs_geometry())
            || layout.values().chain(paint.values()).any(PropValue::needs_geometry);
        let has_uncompiled_inputs = ty.index().is_none() || uncompiled != 0;
        let layer = Layer {
            data: Arc::new(super::LayerData {
                id: old.data.id.clone(),
                ty,
                source: old.data.source.clone(),
                source_layer: old.data.source_layer.clone(),
                min_zoom: input.minzoom.and_then(J::as_f64).unwrap_or(f64::NEG_INFINITY),
                max_zoom: input.maxzoom.and_then(J::as_f64).unwrap_or(f64::INFINITY),
                filter,
                layout,
                paint,
                needs_geometry,
                has_uncompiled_inputs,
            }),
            layout_group_index: old.layout_group_index,
            layout_zoom_group_index: old.layout_zoom_group_index,
        };
        (layer, uncompiled)
    }

    /// Return compiled layers in their original order, omitting entries without a layer type.
    /// [`Layer::layout_group_index`] and [`Layer::layout_zoom_group_index`] index the returned collection after omissions.
    /// Consume the collection in order to preserve these indices.
    pub fn compile(&self) -> CompiledLayers {
        CompiledLayers(self.compile_reporting(&mut |_, _, _| {}))
    }

    /// Keep the original programs and prepare additional paint expressions for
    /// features passing each layer's filter. Recompile after editing the style.
    /// Custom property references use the original programs throughout.
    /// Sharing indices refer to the returned collection, as in [`Self::compile`].
    #[cfg(test)]
    pub fn compile_filtered(&self) -> Vec<super::FilteredLayer> {
        let mut plans = super::filtered::Specializations::default();
        let layers = self.compile_layers(None, &mut |_, _, _| {}, |_, i, layer, paint| {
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
            |source, _, _, _| record_source(source),
        );
        (CompiledLayers(layers), diagnostics)
    }

    /// The problems [`compile_with_diagnostics`](Self::compile_with_diagnostics) reports.
    #[cfg(test)]
    pub fn layer_diagnostics(&self) -> Vec<Diagnostic> {
        self.compile_with_diagnostics().1
    }

    fn compile_reporting(&self, report: &mut dyn FnMut(usize, String, String)) -> Vec<Layer> {
        self.compile_layers(None, report, |_, _, _, _| {})
    }

    fn compile_layers(
        &self,
        reuse: Option<super::incremental::Reuse<'a>>,
        report: &mut dyn FnMut(usize, String, String),
        mut finish: impl FnMut(usize, usize, &Layer, &J),
    ) -> Vec<Layer> {
        let mut layers = Vec::with_capacity(self.layers.len());
        let mut groups = LayoutGroups::default();
        let mut programs = Programs::default();
        programs.reuse = reuse;
        for (index, definition) in self.layers.iter().enumerate() {
            let parent = self.parents.parent(definition);
            let input = LayerInput::new(definition, parent);
            let Some(name) = input.ty.and_then(J::as_str) else {
                report(index, "type".into(), "Expected a string layer type. The layer is skipped.".into());
                continue;
            };
            let ty = LayerType::parse(name);
            let mut report = |path, message| report(index, path, message);
            let state = self.expression_state();
            let mut layer = if let Some(data) = programs.reuse.as_mut().and_then(|r| r.layer(definition, parent)) {
                Layer { data, layout_group_index: 0, layout_zoom_group_index: 0 }
            } else {
                let layer = compile_layer_as(self.spec, state, input, ty, &mut programs, &mut report);
                if let Some(reuse) = &mut programs.reuse {
                    reuse.remember(definition, parent, &layer);
                }
                layer
            };
            groups.assign(layers.len(), input, &mut layer);
            finish(index, layers.len(), &layer, input.paint);
            layers.push(layer);
        }
        layers
    }
}

/// Full and partial compilations use the same equality and original layer order.
#[derive(Default)]
pub(super) struct LayoutGroups<'a> {
    layouts: HashMap<Prehashed<LayoutKey<'a, 5>>, usize>,
    zooms: HashMap<(usize, [Option<&'a J>; 2]), usize>,
}

impl<'a> LayoutGroups<'a> {
    pub(super) fn assign(&mut self, index: usize, input: LayerInput<'a>, layer: &mut Layer) {
        let layout = input.layout_key();
        let zoom = input.zoom_key();
        // Never hash an over-depth declaration, even when it fell back to a default.
        let bounded = |value: &J| match value.as_object() {
            Some(fields) => fields.values().all(|v| crate::check_expression_depth(v).is_ok()),
            None => crate::check_expression_depth(value).is_ok(),
        };
        if layout.iter().chain(&zoom).flatten().copied().all(bounded) {
            let key = Prehashed::new(LayoutKey(layout));
            layer.layout_group_index = *self.layouts.entry(key).or_insert(index);
            layer.layout_zoom_group_index = *self.zooms.entry((layer.layout_group_index, zoom)).or_insert(index);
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

/// Receives the location within the layer and the message of each problem compiling it.
pub(super) type Report<'r> = &'r mut dyn FnMut(String, String);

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

pub(super) const UNCOMPILED_PAINT: u8 = 1;
pub(super) const UNCOMPILED_FILTER: u8 = 2;
pub(super) const UNCOMPILED_LAYOUT: u8 = 4;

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
                    report(format!("filter{}", error.path), error.message);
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
    programs: &mut Programs<'a>,
    report: Report<'_>,
) -> Layer {
    let mut has_uncompiled_inputs = match spec {
        None => ty.index().is_none(),
        Some(spec) => [("layout", layer.layout), ("paint", Some(layer.paint))].iter().any(|(kind, given)| {
            given.is_some_and(|v| v.as_object().is_some_and(|o| !o.is_empty()))
                && !spec[format!("{kind}_{}", ty.name())].is_object()
        }),
    };
    let report = &mut |path, message| {
        has_uncompiled_inputs = true;
        report(path, message);
    };
    let filter = compile_filter(layer.filter, state, &ty, programs, report);
    let layout = compile_properties::<Layout>(spec, state, layer.layout.unwrap_or(&J::Null), &ty, programs, report);
    let paint = compile_properties::<Paint>(spec, state, layer.paint, &ty, programs, report);
    let needs_geometry = filter.as_ref().is_some_and(|f| f.needs_geometry())
        || layout.values().chain(paint.values()).any(PropValue::needs_geometry);
    Layer {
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
            needs_geometry,
            has_uncompiled_inputs,
        }),
        layout_group_index: 0,
        layout_zoom_group_index: 0,
    }
}

#[cfg(test)]
#[path = "custom_reference_tests.rs"]
mod custom_reference_tests;
