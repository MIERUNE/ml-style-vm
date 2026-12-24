//! Compile source-local filter groups and specialize them for visible layers.
use super::{
    Arc, Environment, GeometryType, HashMap, Layer, Matcher, Matches, Mutex, Properties, Vec, supported, try_lock,
};
use crate::{
    EvalContext,
    style::{CompiledLayers, Layout},
};
use alloc::vec;
use core::ops::Range;

/// A layer's position in a shared filter plan. See [`CompiledLayers::filter_groups`].
pub struct FilterGroup {
    group: Arc<Group>,
    // Stable across zoom changes. Members with identical layouts and zoom bounds share a slot.
    pub(super) slot: usize,
}

struct Group {
    index: usize,
    layers: Vec<Layer>,
    static_visibility: bool,
    current: Mutex<Option<Selection>>,
}

struct Selection {
    zooms: Range<f64>,
    slots: Vec<usize>,
    matcher: Arc<Matcher>,
}

impl CompiledLayers {
    /// Group compatible filters by source and source layer, in compilation order.
    /// Unfiltered layers and filters requiring IDs, geometry coordinates or other
    /// unsupported inputs have no group. Evaluate these separately.
    ///
    /// Evaluate one [`FilterGroup`] per distinct [`FilterGroup::index`] for each
    /// input tile. Read the result for each member with [`Matches::features_for`].
    pub fn filter_groups(&self) -> Vec<Option<FilterGroup>> {
        let mut groups = HashMap::default();
        for (i, l) in self.iter().enumerate() {
            if l.filter().is_some_and(|f| supported(f.dependencies())) {
                groups.entry((l.source(), l.source_layer())).or_insert_with(Vec::new).push(i);
            }
        }
        let mut out: Vec<_> = (0..self.len()).map(|_| None).collect();
        for ids in groups.into_values() {
            for (i, group) in self.build_filter_group(&ids) {
                out[i] = Some(group);
            }
        }
        out
    }

    /// Rebuild [`FilterGroup`]s only for the `(source, source_layer)` pairs referenced by
    /// `indices`, returning `(layer_index, group)` for every layer in those pairs in layer order.
    ///
    /// Use this after [`crate::style::LayerEditor::apply_edits`] so edited layers and their
    /// source-layer peers retain shared filter batching without rebuilding unrelated groups.
    pub fn filter_groups_for_layers(&self, indices: &[usize]) -> Vec<(usize, Option<FilterGroup>)> {
        let mut targets = crate::hash::HashSet::default();
        for &i in indices {
            if let Some(layer) = self.get(i) {
                targets.insert((layer.source(), layer.source_layer()));
            }
        }
        if targets.is_empty() {
            return Vec::new();
        }
        let mut affected = Vec::new();
        let mut groups: HashMap<(Option<&str>, Option<&str>), Vec<usize>> = HashMap::default();
        for (i, layer) in self.iter().enumerate() {
            let key = (layer.source(), layer.source_layer());
            if targets.contains(&key) {
                affected.push(i);
                if layer.filter().is_some_and(|f| supported(f.dependencies())) {
                    groups.entry(key).or_default().push(i);
                }
            }
        }
        let mut built = HashMap::default();
        for ids in groups.into_values() {
            for (i, group) in self.build_filter_group(&ids) {
                built.insert(i, group);
            }
        }
        affected.into_iter().map(|i| (i, built.remove(&i))).collect()
    }

    fn build_filter_group(&self, ids: &[usize]) -> Vec<(usize, FilterGroup)> {
        let mut slots = HashMap::default();
        let mut layers = Vec::new();
        for &i in ids {
            slots.entry(self[i].layout_zoom_group_index()).or_insert_with(|| {
                layers.push(self[i].clone());
                layers.len() - 1
            });
        }
        let static_visibility = layers
            .iter()
            .all(|l| l.layout_properties().get(Layout::Visibility).is_none_or(|v| v.is_input_independent()));
        let group = Arc::new(Group { index: ids[0], layers, static_visibility, current: Mutex::new(None) });
        ids.iter()
            .map(|&i| (i, FilterGroup { group: group.clone(), slot: slots[&self[i].layout_zoom_group_index()] }))
            .collect()
    }
}

impl FilterGroup {
    /// Index of the first participating layer in this group within this compilation.
    pub fn index(&self) -> usize {
        self.group.index
    }

    /// Match all visible members in input order. Display zoom selects layers
    /// and the environment's filter zoom evaluates their predicates.
    /// The accessor may run more than once per record and must return the same inputs each time.
    pub fn evaluate_many<T>(
        &self,
        env: &Environment<'_>,
        features: &[T],
        parts: impl Fn(&T) -> (&Properties, GeometryType),
    ) -> Matches {
        self.group.visible(env).scan(env).evaluate_many(features, parts)
    }
}

impl Group {
    fn visible(&self, env: &Environment<'_>) -> Arc<Matcher> {
        let z = env.globals.zoom;
        if self.static_visibility
            && let Some(guard) = try_lock(&self.current)
            && let Some(prev) = guard.as_ref()
            && prev.zooms.contains(&z)
        {
            return prev.matcher.clone();
        }
        // Evaluate outside the lock. Dynamic visibility may call user code.
        let ctx = EvalContext::from(env);
        let mut zooms = f64::NEG_INFINITY..f64::INFINITY;
        let mut slots = Vec::new();
        for (i, l) in self.layers.iter().enumerate() {
            if self.static_visibility {
                for bound in [l.min_zoom(), l.max_zoom()] {
                    if bound <= z {
                        zooms.start = zooms.start.max(bound);
                    } else {
                        zooms.end = zooms.end.min(bound);
                    }
                }
            }
            if !l.is_hidden(&ctx) {
                slots.push(i);
            }
        }
        if z.is_nan() {
            zooms = 0.0..0.0;
        }
        if let Some(mut guard) = try_lock(&self.current)
            && let Some(prev) = guard.as_mut()
            && prev.slots == slots
        {
            prev.zooms = zooms;
            return prev.matcher.clone();
        }
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.matcher_plans += 1);
        let mut matcher = Matcher::new(slots.iter().map(|&i| &self.layers[i])).expect("validated filter group");
        if slots.len() < self.layers.len() {
            // Map compact results back to stable slots once per selection, not once per tile.
            let mut rows = vec![matcher.row_count; self.layers.len()];
            matcher.row_count += 1;
            for (&i, &row) in slots.iter().zip(matcher.rows.iter()) {
                rows[i] = row;
            }
            matcher.rows = rows.into();
        }
        let matcher = Arc::new(matcher);
        if let Some(mut guard) = try_lock(&self.current) {
            *guard = Some(Selection { zooms, slots, matcher: matcher.clone() });
        }
        matcher
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_layouts_reuse_a_slot_only_for_identical_zoom_bounds() {
        let (layers, _) = CompiledLayers::compile(&serde_json::json!({"layers":[
            {"id":"low","type":"line","source":"s","filter":["has","k"],"maxzoom":10},
            {"id":"copy","ref":"low","paint":{"line-width":2}},
            {"id":"high","type":"line","source":"s","filter":["has","k"],"minzoom":10}
        ]}));
        let groups = layers.filter_groups();
        let slot = |i: usize| groups[i].as_ref().unwrap().slot;
        assert_eq!(slot(0), slot(1));
        assert_ne!(slot(0), slot(2));
    }

    #[test]
    fn selection_survives_replacement_and_uses_half_open_display_intervals() {
        let (layers, _) = CompiledLayers::compile(&serde_json::json!({"layers":[
            {"id":"a","type":"line","source":"s","filter":["has","a"],"minzoom":4,"maxzoom":6},
            {"id":"b","type":"line","source":"s","filter":["has","b"],"minzoom":6}
        ]}));
        let groups = layers.filter_groups();
        let group = &groups[0].as_ref().unwrap().group;
        let low = group.visible(&Environment::at_zoom(4.));
        assert!(Arc::ptr_eq(&low, &group.visible(&Environment::at_zoom(5.75).with_filter_zoom(8.))));
        assert!(!Arc::ptr_eq(&low, &group.visible(&Environment::at_zoom(6.))));
        let rows = [Properties::Object(Arc::new([("a".into(), crate::Value::Null)].into_iter().collect()))];
        let old = low.scan(&Environment::at_zoom(4.)).evaluate_many(&rows, |p| (p, GeometryType::LineString));
        assert_eq!(old.features(0), [0]);
        assert!(old.features(1).is_empty());
    }
}
