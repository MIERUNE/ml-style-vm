//! Static analysis of feature property, feature state and global state reads on the compiled tree.

use crate::property::PropertyRepr;
use crate::style::{Layer, Layout, Style, token_ranges};
use crate::{Dependencies, Expr, Expression, Node, PropertyValue, Value};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::string::ToString;
use alloc::{collections::BTreeSet, sync::Arc};
use core::ops::Range;

/// Keys that evaluation may read, such as feature properties or feature state.
/// The analysis visits all branches and `let` bindings. For feature properties,
/// it does not include feature IDs, geometry or feature state.
///
/// ```
/// use ml_style_vm::{analysis::PropertyKeys, compile_filter};
/// use serde_json::json;
///
/// let filter = compile_filter(&json!(["==", "class", "primary"]), None).unwrap();
/// assert_eq!(filter.property_keys(), PropertyKeys::Known(["class".into()].into()));
/// ```
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PropertyKeys {
    /// A sorted set of possible keys. An empty set means no keys are needed.
    Known(BTreeSet<String>),
    /// The keys cannot be bounded statically. Assume any key may be needed.
    All,
}

impl PropertyKeys {
    /// Whether `key` may be needed. Always true for [`Self::All`].
    pub fn contains(&self, key: &str) -> bool {
        match self {
            Self::Known(keys) => keys.contains(key),
            Self::All => true,
        }
    }

    /// Whether no keys are needed. Always false for [`Self::All`].
    pub fn is_empty(&self) -> bool {
        matches!(self, Self::Known(keys) if keys.is_empty())
    }

    fn collect(visit: impl FnOnce(&mut BTreeSet<String>) -> Option<()>) -> Self {
        let mut keys = BTreeSet::new();
        match visit(&mut keys) {
            Some(()) => Self::Known(keys),
            None => Self::All,
        }
    }

    /// Union of the feature property keys needed by the supplied style layers. Stops at the first [`Self::All`].
    pub fn for_layers<'a>(layers: impl IntoIterator<Item = &'a Layer>) -> Self {
        Self::collect(|keys| layers.into_iter().try_for_each(|layer| layer.collect_keys(keys)))
    }
}

/// Global state references grouped by the part of a layer that reads them.
/// A key may occur in several groups. Visibility is separate from other layout values.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct LayerGlobalStateKeys {
    /// Keys used by the layer filter.
    pub filter: BTreeSet<String>,
    /// Keys used by layout properties other than visibility.
    pub layout: BTreeSet<String>,
    /// Keys used by paint properties.
    pub paint: BTreeSet<String>,
    /// Keys used by the visibility expression.
    pub visibility: BTreeSet<String>,
}

impl LayerGlobalStateKeys {
    /// Whether none of the layer's filter, layout, paint or visibility expressions read global state.
    pub fn is_empty(&self) -> bool {
        self.filter.is_empty() && self.layout.is_empty() && self.paint.is_empty() && self.visibility.is_empty()
    }
}

impl Expression {
    /// Literal `global-state` keys referenced in any branch or binding of this
    /// expression or filter. Includes keys whose values were bound at compile
    /// time, even when no runtime global state dependency remains.
    pub fn global_state_keys(&self) -> BTreeSet<String> {
        let mut keys = BTreeSet::new();
        self.collect_global_state_keys(&mut keys);
        keys
    }

    fn collect_global_state_keys(&self, keys: &mut BTreeSet<String>) {
        self.all_global_state_keys(|key| {
            keys.insert(key.to_owned());
            true
        });
    }

    // The editor stages defaults in key order.
    pub(crate) fn reads_changed_default(&self, sorted: &[String]) -> bool {
        !self.all_global_state_keys(|key| sorted.binary_search_by(|name| name.as_str().cmp(key)).is_err())
    }

    // Incremental compilation can stop on the first changed default without allocating a set.
    pub(crate) fn all_global_state_keys(&self, mut predicate: impl FnMut(&str) -> bool) -> bool {
        fn visit(e: &Expr, predicate: &mut impl FnMut(&str) -> bool) -> Option<()> {
            if let Node::GlobalState(key) = &e.node {
                return predicate(key).then_some(());
            }
            e.try_each_child(|child| visit(child, predicate))
        }
        // A bound snapshot can still have state reads even when no runtime
        // dependency remains. Otherwise skip unrelated trees entirely.
        if self.global_state.is_none() && !self.dependencies.contains(Dependencies::GLOBAL_STATE) {
            return true;
        }
        visit(&self.expr, &mut predicate).is_some()
    }

    /// Feature state keys read by `["feature-state", key]` in any branch or
    /// `let` binding of this expression. A computed key requires
    /// [`PropertyKeys::All`].
    pub fn feature_state_keys(&self) -> PropertyKeys {
        PropertyKeys::collect(|keys| self.collect_feature_state_keys(keys))
    }

    fn collect_feature_state_keys(&self, keys: &mut BTreeSet<String>) -> Option<()> {
        fn visit(e: &Expr, keys: &mut BTreeSet<String>) -> Option<()> {
            if Dependencies::direct(e).contains(Dependencies::FEATURE_STATE) {
                let Node::Compound { args, .. } = &e.node else { return None };
                let Node::Literal(Value::String(key)) = &args.first()?.node else { return None };
                keys.insert(key.to_string());
            }
            e.try_each_child(|child| visit(child, keys))
        }
        if self.dependencies().contains(Dependencies::FEATURE_STATE) {
            visit(&self.expr, keys)?;
        }
        Some(())
    }

    /// Feature properties read by this expression or filter, including legacy filters.
    /// A computed key or `["properties"]` requires [`PropertyKeys::All`]. An explicit
    /// object argument to `get` or `has` is traversed for its own feature reads.
    pub fn property_keys(&self) -> PropertyKeys {
        PropertyKeys::collect(|keys| self.collect_keys(keys))
    }

    fn collect_keys(&self, keys: &mut BTreeSet<String>) -> Option<()> {
        self.visit_property_keys(&mut |key| {
            keys.insert(key.to_string());
        })
    }

    // Keep filter_inputs' borrowed key storage and traversal order. No set is built
    // when a renderer only needs the inputs for filter memoization.
    pub(super) fn visit_property_keys(&self, add: &mut impl FnMut(&Arc<str>)) -> Option<()> {
        fn visit(e: &Expr, add: &mut impl FnMut(&Arc<str>)) -> Option<()> {
            let deps = Dependencies::direct(e);
            if deps.contains(Dependencies::FEATURE_PROPERTIES) {
                let Node::Compound { args, .. } = &e.node else { return None };
                let Node::Literal(Value::String(key)) = &args.first()?.node else { return None };
                add(key);
            }
            e.try_each_child(|child| visit(child, add))
        }
        if self.dependencies().contains(Dependencies::FEATURE_PROPERTIES) {
            visit(&self.expr, add)?;
        }
        Some(())
    }
}

impl PropertyValue {
    /// Global state keys referenced by this property. Constants and legacy
    /// stop functions have no global state reads.
    pub fn global_state_keys(&self) -> BTreeSet<String> {
        self.as_expression().map(Expression::global_state_keys).unwrap_or_default()
    }

    /// Feature state keys read when evaluating this property. Constants and
    /// legacy stop functions read no feature state. A computed key requires
    /// [`PropertyKeys::All`].
    pub fn feature_state_keys(&self) -> PropertyKeys {
        PropertyKeys::collect(|keys| self.collect_feature_state_keys(keys))
    }

    fn collect_feature_state_keys(&self, keys: &mut BTreeSet<String>) -> Option<()> {
        match &self.0 {
            PropertyRepr::Expr(expr) => expr.collect_feature_state_keys(keys),
            PropertyRepr::Constant(_) | PropertyRepr::Function(_) => Some(()),
        }
    }

    /// Feature properties read when evaluating the value, including legacy functions.
    /// Use [`Layer::property_keys`] to include subsequent text and icon token substitution.
    pub fn property_keys(&self) -> PropertyKeys {
        PropertyKeys::collect(|keys| self.collect_keys(keys))
    }

    fn collect_keys(&self, keys: &mut BTreeSet<String>) -> Option<()> {
        match &self.0 {
            PropertyRepr::Constant(_) => {}
            PropertyRepr::Expr(expr) => expr.collect_keys(keys)?,
            PropertyRepr::Function(f) if !self.is_feature_constant() => {
                keys.insert(f.property()?.to_owned());
            }
            PropertyRepr::Function(_) => {}
        }
        Some(())
    }

    fn collect_tokens(&self, keys: &mut BTreeSet<String>) -> Option<()> {
        let mut scan = |text: &str| keys.extend(token_ranges(text).map(|key| text[key].to_owned()));
        let mut value = |v: &Value| match v {
            Value::String(s) => scan(s),
            Value::Formatted(f) => f.sections.iter().for_each(|section| scan(&section.text)),
            Value::Null => {}
            _ => scan(&v.to_js_string()),
        };
        match &self.0 {
            PropertyRepr::Constant(v) => value(v),
            PropertyRepr::Function(f) => f.camera_outputs().for_each(value),
            // A custom reference table may supply an expression as a default template.
            PropertyRepr::Expr(_) => return None,
        }
        Some(())
    }
}

impl Layer {
    /// Group global state references for selective invalidation. Returns
    /// `None` for incomplete layers, where skipping an update may be unsafe.
    /// Call once per style revision and retain the result across state changes.
    pub fn global_state_keys(&self) -> Option<LayerGlobalStateKeys> {
        if self.has_uncompiled_inputs() {
            return None;
        }
        let mut keys = LayerGlobalStateKeys::default();
        if let Some(filter) = self.filter() {
            filter.collect_global_state_keys(&mut keys.filter);
        }
        for (name, value) in self.layout_properties().named_values() {
            if let Some(expr) = value.as_expression() {
                expr.collect_global_state_keys(if name == "visibility" {
                    &mut keys.visibility
                } else {
                    &mut keys.layout
                });
            }
        }
        for value in self.paint_properties().values() {
            if let Some(expr) = value.as_expression() {
                expr.collect_global_state_keys(&mut keys.paint);
            }
        }
        Some(keys)
    }

    /// Feature state keys read by this layer's paint properties. Per the
    /// MapLibre Style Spec, `feature-state` is only valid in paint properties.
    /// A computed key or uncompiled declaration requires [`PropertyKeys::All`].
    pub fn feature_state_keys(&self) -> PropertyKeys {
        PropertyKeys::collect(|keys| self.collect_feature_state_keys(keys))
    }

    fn collect_feature_state_keys(&self, keys: &mut BTreeSet<String>) -> Option<()> {
        if self.has_uncompiled_inputs() {
            return None;
        }
        for value in self.paint_properties().values() {
            value.collect_feature_state_keys(keys)?;
        }
        Some(())
    }

    /// Union of filter, layout and paint reads, including `{name}` substitutions in
    /// `text-field` and `icon-image`. Uncompiled declarations require [`PropertyKeys::All`].
    pub fn property_keys(&self) -> PropertyKeys {
        PropertyKeys::collect(|keys| self.collect_keys(keys))
    }

    fn collect_keys(&self, keys: &mut BTreeSet<String>) -> Option<()> {
        if self.data.has_uncompiled_inputs {
            return None;
        }
        if let Some(filter) = &self.data.filter {
            filter.collect_keys(keys)?;
        }
        for value in self.data.layout.values().chain(self.data.paint.values()) {
            value.collect_keys(keys)?;
        }
        for key in [Layout::TextField, Layout::IconImage] {
            if let Some(value) = self.data.layout.get(key)
                && self.data.layout.resolves_tokens(key)
            {
                value.collect_tokens(keys)?;
            }
        }
        Some(())
    }
}

impl Style {
    /// Keys read by layers for this exact source and source layer over a half-open
    /// range of **style** zooms. Pass `None` for layers without `source-layer`.
    /// Includes all branches of intersecting layers regardless of visibility.
    /// See [`Self::filtered_property_keys`] to also rule out impossible filters.
    ///
    /// This covers layer evaluation only. Retain any keys used by source processing
    /// (such as `promoteId`, GeoJSON filters or clustering) and by the host separately.
    pub fn property_keys(&self, source: &str, source_layer: Option<&str>, zooms: Range<f64>) -> PropertyKeys {
        PropertyKeys::for_layers(self.source_layers(source, source_layer, zooms))
    }

    /// Like [`Self::property_keys`], skipping layers whose filters cannot pass.
    /// Pass `None` when filter and display zoom are identical. Otherwise provide
    /// the half-open range of all possible filter zooms, including overzoom.
    /// Retains all potential reads of each remaining layer.
    pub fn filtered_property_keys(
        &self,
        source: &str,
        source_layer: Option<&str>,
        display_zooms: Range<f64>,
        filter_zooms: Option<Range<f64>>,
    ) -> PropertyKeys {
        if filter_zooms.as_ref().is_some_and(Range::is_empty) {
            return PropertyKeys::Known(BTreeSet::new());
        }
        let layers = self.source_layers(source, source_layer, display_zooms.clone());
        PropertyKeys::for_layers(layers.filter(|layer| {
            if let Some(range) = &filter_zooms {
                return !layer.constraints_at_filter_zooms(range.clone()).is_impossible();
            }
            !layer.filter_constraints(display_zooms.clone()).is_impossible()
        }))
    }

    fn source_layers<'a>(
        &'a self,
        source: &'a str,
        source_layer: Option<&'a str>,
        zooms: Range<f64>,
    ) -> impl Iterator<Item = &'a Layer> {
        self.layers.iter().filter(move |layer| {
            layer.data.source.as_deref() == Some(source)
                && layer.data.source_layer.as_deref() == source_layer
                && layer.data.min_zoom.max(zooms.start) < layer.data.max_zoom.min(zooms.end)
        })
    }
}
