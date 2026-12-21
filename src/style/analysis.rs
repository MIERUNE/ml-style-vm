use super::Style;
use crate::{
    FilterConstraints, PropertyKeys,
    source::{PromoteId, Source},
};
use alloc::borrow::ToOwned;
use alloc::collections::{BTreeMap, btree_map::Entry};
use alloc::string::String;
use alloc::vec::Vec;
use core::ops::Range;

/// Inputs for one source and source-layer pair across all matching layers.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct SourceRequirements {
    /// Attributes read by matching layers, plus the source's applicable `promoteId` key.
    pub properties: PropertyKeys,
    /// Necessary conditions only. A candidate still needs its layer filters.
    pub constraints: FilterConstraints,
    /// IDs of layers contributing to these requirements.
    pub layers: Vec<String>,
    /// Spatial expressions need feature coordinates during evaluation.
    pub needs_geometry: bool,
}

/// Requirements indexed by source ID and optional source-layer name.
pub type StyleRequirements = BTreeMap<(String, Option<String>), SourceRequirements>;

impl PropertyKeys {
    /// Retain the property used as a feature ID, even if no expression directly
    /// reads its name. Pass the tile layer name for vector sources and `None`
    /// for GeoJSON. This does not include inputs to filters or clustering.
    pub fn include_promote_id(&mut self, source: &Source, layer: Option<&str>) {
        let Self::Known(keys) = self else { return };
        let key = match source {
            Source::Vector(tile) => match &tile.promote_id {
                Some(PromoteId::Property(key)) => Some(key.as_str()),
                Some(id) => layer.and_then(|name| id.property_for_layer(name)),
                None => None,
            },
            Source::GeoJson(geo) => geo.options.promote_id.as_deref().or(geo.options.layer_promote_id.as_deref()),
            _ => None,
        };
        if let Some(key) = key {
            keys.insert(key.to_owned());
        }
    }
}

impl Style {
    /// Group potential layer reads by source. The same half-open range is used
    /// for display and filter zoom. Includes `promoteId` so that
    /// trimming attributes preserves feature IDs. Retain inputs to GeoJSON
    /// filters, clustering and application code separately.
    pub fn requirements(&self, zooms: Range<f64>) -> StyleRequirements {
        self.collect_requirements(zooms, None)
    }

    /// Use independent half-open ranges for layer visibility and filter evaluation.
    /// Includes the same `promoteId` keys as [`Self::requirements`].
    /// Returned constraint ranges refer to filter zoom. Include every display zoom
    /// that can reuse the tile, and use `z..z.next_up()` for a single tile zoom.
    /// This assumes every pair of zooms is possible, so it can retain extra inputs.
    pub fn requirements_with_filter_zooms(&self, display: Range<f64>, filters: Range<f64>) -> StyleRequirements {
        self.collect_requirements(display, Some(filters))
    }

    fn collect_requirements(&self, zooms: Range<f64>, filters: Option<Range<f64>>) -> StyleRequirements {
        let mut groups = StyleRequirements::new();
        if zooms.is_empty() || filters.as_ref().is_some_and(Range::is_empty) {
            return groups;
        }
        for layer in &self.layers {
            let Some(source) = &layer.data.source else { continue };
            let constraints = if let Some(domain) = &filters {
                if layer.data.min_zoom.max(zooms.start) >= layer.data.max_zoom.min(zooms.end) {
                    continue;
                }
                layer.constraints_at_filter_zooms(domain.clone())
            } else {
                layer.filter_constraints(zooms.clone())
            };
            if constraints.is_impossible() {
                continue;
            }
            let needs_geometry = layer.data.needs_geometry || layer.data.has_uncompiled_inputs;
            match groups.entry((source.clone(), layer.data.source_layer.clone())) {
                Entry::Vacant(slot) => {
                    slot.insert(SourceRequirements {
                        properties: layer.property_keys(),
                        constraints,
                        layers: vec![layer.data.id.clone()],
                        needs_geometry,
                    });
                }
                Entry::Occupied(mut slot) => {
                    let group = slot.get_mut();
                    group.layers.push(layer.data.id.clone());
                    group.needs_geometry |= needs_geometry;
                    if let PropertyKeys::Known(keys) = &mut group.properties {
                        match layer.property_keys() {
                            PropertyKeys::Known(more) => keys.extend(more),
                            PropertyKeys::All => group.properties = PropertyKeys::All,
                        }
                    }
                    group.constraints.union(constraints, filters.as_ref().unwrap_or(&zooms));
                }
            }
        }
        // Resolve ID selection once per surviving group, including groups that
        // only read the ID indirectly through feature state.
        for (id, source) in &self.sources {
            if !matches!(source, Source::Vector(t) if t.promote_id.is_some())
                && !matches!(source, Source::GeoJson(g) if g.options.promote_id.is_some() || g.options.layer_promote_id.is_some())
            {
                continue;
            }
            for ((name, layer), group) in groups.range_mut((id.clone(), None)..) {
                if name != id {
                    break;
                }
                group.properties.include_promote_id(source, layer.as_deref());
            }
        }
        groups
    }
}
