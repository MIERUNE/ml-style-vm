//! Owned, layer-major results for filters over properties and geometry types.
use super::{
    D, DEFAULT_TILE_BUDGET, Environment, Feature, HashMap, Layer, LayerPlan, LayerScan, Properties, tiles::TileCache,
};
use crate::{
    GeometryType, PropertyRef, Value,
    analysis::{EqualityKey, FilterInputs},
    sync::{Mutex, try_lock},
};
use alloc::{string::String, sync::Arc, vec, vec::Vec};

mod group;
pub use group::FilterGroup;

fn supported(inputs: D) -> bool {
    (D::FEATURE_PROPERTIES | D::GEOMETRY_TYPE | D::ZOOM).contains(inputs)
}

const MAX_KEYS: usize = 16;
const SAMPLE: usize = 64;

/// A filter needs more than properties, geometry type and zoom.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatcherError {
    /// Zero-based position of the first unsupported layer.
    pub layer: usize,
    /// All inputs read by this filter.
    pub dependencies: D,
}
impl core::fmt::Display for MatcherError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "layer {} requires additional filter inputs ({:?})", self.layer, self.dependencies)
    }
}
impl core::error::Error for MatcherError {}

/// Select feature indices for each layer of a single source and source-layer.
/// Select visible layers before construction. Use [`LayerPlan`] for paint or spatial filters.
pub struct Matcher {
    rows: Arc<[usize]>,
    row_count: usize,
    all: Option<usize>,
    by_key: HashMap<String, HashMap<EqualityKey, usize>>,
    // Map the compact residual plan back to output lists.
    slots: Vec<usize>,
    classes: Option<FilterInputs>,
    remaining: Option<LayerPlan>,
    warm: Mutex<Option<TileCache>>,
}

/// Owned indices into the original input. Each list is in ascending feature order.
#[derive(Debug)]
pub struct Matches {
    indices: Vec<Vec<usize>>,
    rows: Arc<[usize]>,
    len: usize,
}
impl Matches {
    /// Feature indices for a layer in the order supplied to [`Matcher::new`],
    /// or at [`FilterGroup::slot`] for grouped evaluation.
    ///
    /// # Panics
    /// Panics if the layer index is out of bounds.
    pub fn features(&self, layer: usize) -> &[usize] {
        &self.indices[self.rows[layer]]
    }

    /// Indices matching at least one layer, in input order without duplicates.
    pub fn union(&self) -> Vec<usize> {
        let mut keep = vec![false; self.len];
        for row in &self.indices {
            for &i in row {
                keep[i] = true;
            }
        }
        keep.into_iter().enumerate().filter_map(|(i, ok)| ok.then_some(i)).collect()
    }
}

impl Matcher {
    /// Compile filters in layer order. Unfiltered layers match every feature.
    ///
    /// # Errors
    /// Returns the first layer that reads inputs beyond properties, geometry type and zoom.
    pub fn new<'a>(layers: impl IntoIterator<Item = &'a Layer>) -> Result<Self, MatcherError> {
        let mut by_key: HashMap<String, HashMap<EqualityKey, usize>> = HashMap::default();
        let mut rows = Vec::new();
        let mut all = None;
        let mut slots = Vec::new();
        let mut other = Vec::new();
        let mut row_count = 0;
        let mut allocate = || {
            let slot = row_count;
            row_count += 1;
            slot
        };
        for (layer, l) in layers.into_iter().enumerate() {
            let Some(filter) = l.filter() else {
                rows.push(*all.get_or_insert_with(&mut allocate));
                continue;
            };
            let dependencies = filter.dependencies();
            if !supported(dependencies) {
                return Err(MatcherError { layer, dependencies });
            }
            let row = if let Some(eq) = filter.filter_equality()
                && eq.exact
                && let Some(key) = PropertyRef::from(eq.value).equality_key()
            {
                *by_key.entry(eq.key.into()).or_default().entry(key).or_insert_with(&mut allocate)
            } else {
                let slot = allocate();
                other.push(l);
                slots.push(slot);
                slot
            };
            rows.push(row);
        }
        let classes = class_inputs(&other);
        let remaining = (!other.is_empty()).then(|| LayerPlan::filters_only(other));
        Ok(Self { rows: rows.into(), row_count, all, by_key, slots, classes, remaining, warm: Mutex::new(None) })
    }

    // Return the length of the prefix dispatched with one dictionary. The
    // caller handles any remaining features using ordinary property lookups.
    fn dispatch_tags<T>(
        &self,
        features: &[T],
        parts: &impl Fn(&T) -> (&Properties, GeometryType),
        indices: &mut [Vec<usize>],
    ) -> usize {
        if self.by_key.is_empty() || self.by_key.len() > MAX_KEYS || features.len() < 32 {
            return 0;
        }
        // On native targets two direct lookups are competitive with building
        // a per-key dispatch table. WASM benefits from sharing even two keys.
        if cfg!(not(target_family = "wasm")) && self.by_key.len() == 2 {
            return 0;
        }
        let Properties::Tags(first) = parts(&features[0]).0 else { return 0 };
        let table = first.table();
        // Bound setup work even when scanning a small slice of a large tile.
        let limit = features.len().saturating_mul(4).min(16_384);
        if table.keys.len() > limit || table.values.len() > limit {
            return 0;
        }
        let missing = table.values.len();
        if self.by_key.len() == 1 {
            let (name, map) = self.by_key.iter().next().unwrap();
            let keys: Vec<_> = table.keys().map(|k| k == name).collect();
            // Cache both hits and misses. The extra entry represents absent
            // properties, which equality expressions read as null.
            let mut memo = vec![usize::MAX; missing + 1];
            for (i, f) in features.iter().enumerate() {
                let Properties::Tags(tags) = parts(f).0 else { return i };
                if !Arc::ptr_eq(table, tags.table()) {
                    return i;
                }
                let value = tag_index(tags, &keys, missing);
                let slot = &mut memo[value];
                if *slot == usize::MAX {
                    *slot = table
                        .value(value as u32)
                        .unwrap_or(PropertyRef::Null)
                        .equality_key()
                        .and_then(|key| map.get(&key).copied())
                        .unwrap_or(indices.len());
                }
                if let Some(row) = indices.get_mut(*slot) {
                    row.push(i);
                }
            }
        } else {
            // Several keys share one forward pass. Keep the last valid pair
            // even when different dictionary indices name the same property.
            let maps: Vec<_> = self.by_key.iter().collect();
            let keys: Vec<_> = table.keys().map(|k| maps.iter().position(|(name, _)| k == *name)).collect();
            // A dictionary index can occur under multiple keys. Reuse the
            // answer only for the same key, and precompute missing slots.
            let mut memo = vec![(usize::MAX, 0usize); missing];
            let null = PropertyRef::Null.equality_key().unwrap();
            let absent: Vec<_> = maps.iter().map(|(_, map)| map.get(&null).copied().unwrap_or(indices.len())).collect();
            let mut values = [None; MAX_KEYS];
            for (i, f) in features.iter().enumerate() {
                let Properties::Tags(tags) = parts(f).0 else { return i };
                if !Arc::ptr_eq(table, tags.table()) {
                    return i;
                }
                for (k, v) in tags.pairs() {
                    if let Some(Some(j)) = keys.get(k as usize)
                        && (v as usize) < missing
                    {
                        values[*j] = Some(v);
                    }
                }
                for (j, (_, map)) in maps.iter().enumerate() {
                    let slot = if let Some(v) = values[j].take() {
                        let entry = &mut memo[v as usize];
                        if entry.0 != j {
                            *entry = (
                                j,
                                table
                                    .value(v)
                                    .and_then(PropertyRef::equality_key)
                                    .and_then(|k| map.get(&k).copied())
                                    .unwrap_or(indices.len()),
                            );
                        }
                        entry.1
                    } else {
                        absent[j]
                    };
                    if let Some(row) = indices.get_mut(slot) {
                        row.push(i);
                    }
                }
            }
        }
        features.len()
    }

    /// Bind the filter zoom for this worker. Scans may run concurrently.
    pub fn scan<'a>(&'a self, env: &Environment<'a>) -> MatcherScan<'a> {
        MatcherScan { matcher: self, remaining: self.remaining.as_ref().map(|p| p.scan(env)) }
    }
}

/// Worker-local buffers bound to a [`Matcher`] and an environment.
pub struct MatcherScan<'a> {
    matcher: &'a Matcher,
    remaining: Option<LayerScan<'a>>,
}

impl MatcherScan<'_> {
    /// Match a slice without retaining it. The accessor must return the same
    /// properties and type for repeated calls on the same feature during evaluation.
    pub fn evaluate_many<T>(&mut self, features: &[T], parts: impl Fn(&T) -> (&Properties, GeometryType)) -> Matches {
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.matcher_inputs += features.len());
        let m = self.matcher;
        let mut indices = vec![Vec::new(); m.row_count];
        if let Some(row) = m.all {
            indices[row].extend(0..features.len());
        }
        let done = m.dispatch_tags(features, &parts, &mut indices);
        if done < features.len() {
            for (key, map) in &m.by_key {
                for (i, f) in features.iter().enumerate().skip(done) {
                    if let Some(v) = parts(f).0.get(key).unwrap_or(PropertyRef::Null).equality_key()
                        && let Some(&slot) = map.get(&v)
                    {
                        indices[slot].push(i);
                    }
                }
            }
        }
        if let Some(scan) = &mut self.remaining {
            let make = |f: &T| {
                let (p, k) = parts(f);
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|p| p.owned_features += 1);
                Feature::new(p.clone()).with_geometry_type(k)
            };
            if let Some(info) = &m.classes
                && let Some((ids, first)) =
                    classify(features, &parts, info, m.slots.len(), scan.plan.group_keys.is_some())
            {
                #[cfg(feature = "internal-filter-profile")]
                crate::filter_profile::update(|p| p.classified_rows += first.len());
                let input: Vec<_> = first.iter().map(|&i| make(&features[i])).collect();
                let mut hits = vec![Vec::new(); first.len()];
                scan.evaluate_many(&input, |i, s, _| hits[i].push(m.slots[s])).expect("validated matcher inputs");
                for (i, id) in ids.into_iter().enumerate() {
                    for &slot in &hits[id] {
                        indices[slot].push(i);
                    }
                }
            } else {
                // Only zoom and feature inputs can vary. TileCache::prepare invalidates
                // both zooms. Never hold a lock during evaluation or user callbacks.
                let reuse = scan.plan.group_keys.is_some()
                    && features.len() >= super::grouped::SAMPLE
                    && matches!(parts(&features[0]).0, Properties::Tags(_));
                if reuse && let Some(cache) = try_lock(&m.warm).and_then(|mut slot| slot.take()) {
                    scan.tiles = cache;
                }
                let start = if reuse {
                    let mut ctx = crate::EvalContext::from(&scan.environment);
                    scan.grouped_inputs(
                        &mut ctx,
                        features.len(),
                        |i| {
                            let (p, k) = parts(&features[i]);
                            super::grouped::Input::Parts(p, k)
                        },
                        &mut |i, s, _| indices[m.slots[s]].push(i),
                    )
                } else if scan.plan.group_keys.is_none() {
                    visit_tag_prefix(scan, features, &parts, &m.slots, &mut indices)
                } else {
                    0
                };
                if start < features.len() {
                    let input: Vec<_> = features[start..].iter().map(make).collect();
                    scan.evaluate_many(&input, |i, s, _| indices[m.slots[s]].push(start + i))
                        .expect("validated matcher inputs");
                }
                if reuse
                    && let Some(mut slot) = try_lock(&m.warm)
                    && slot.is_none()
                {
                    *slot = Some(core::mem::replace(&mut scan.tiles, TileCache::new(DEFAULT_TILE_BUDGET)));
                }
            }
        }
        Matches { indices, rows: m.rows.clone(), len: features.len() }
    }
}

// Keep short-filter dispatch out of the grouped scan's hot path.
#[inline(never)]
fn visit_tag_prefix<T>(
    scan: &mut LayerScan<'_>,
    features: &[T],
    parts: &impl Fn(&T) -> (&Properties, GeometryType),
    slots: &[usize],
    indices: &mut [Vec<usize>],
) -> usize {
    // A cache row with no hits is skipped, so all layers must have a filter.
    if !matches!(&scan.plan.selection, super::LayerSelection::Direct(rows) if rows.iter().all(Option::is_some)) {
        return 0;
    }
    let mut ctx = crate::EvalContext::from(&scan.environment);
    ctx.set_zoom(scan.filter_zoom);
    scan.filters.visit_matching_inputs(&ctx, features, parts, &mut |i, row| {
        scan.plan.selection.visit(row, &mut scan.accepted, |s| indices[slots[s]].push(i));
    })
}

fn class_inputs(layers: &[&Layer]) -> Option<FilterInputs> {
    let mut properties = Vec::new();
    let mut geometry_type = false;
    for l in layers {
        let inputs = l.filter()?.filter_inputs()?;
        properties.extend(inputs.properties);
        geometry_type |= inputs.geometry_type;
    }
    properties.sort_unstable();
    properties.dedup();
    (properties.len() <= MAX_KEYS).then_some(FilterInputs { properties, geometry_type })
}

// Return a distinct sentinel for absence. Invalid pairs cannot shadow an
// earlier valid value, even with repeated names in the dictionary.
fn tag_index(tags: &crate::TagRange, keys: &[bool], missing: usize) -> usize {
    tags.pairs()
        .rev()
        .find_map(|(k, v)| (keys.get(k as usize) == Some(&true) && (v as usize) < missing).then_some(v as usize))
        .unwrap_or(missing)
}

// Assign class IDs before constructing owned Features for the residual plan.
fn classify_tags<T>(
    features: &[T],
    parts: &impl Fn(&T) -> (&Properties, GeometryType),
    key: &str,
) -> Option<(Vec<usize>, Vec<usize>)> {
    // Bound scratch space even if a small selection references a large dictionary.
    const MAX_DICTIONARY: usize = 8192;
    const PREFIX: usize = 32;
    if features.len() < PREFIX {
        return None;
    }
    let Properties::Tags(tags) = parts(&features[0]).0 else { return None };
    let table = tags.table();
    let missing = table.values.len();
    if missing > MAX_DICTIONARY || table.keys.len() > MAX_DICTIONARY {
        return None;
    }

    // A name can occupy multiple slots. Match Properties::get: the last valid
    // pair wins, and a missing property has its own class distinct from null.
    let slots: Vec<_> = table.keys().map(|name| name == key).collect();
    let mut seen = vec![usize::MAX; missing + 1];
    let mut first = Vec::new();
    let mut ids = Vec::with_capacity(features.len());
    for (i, f) in features.iter().enumerate() {
        let Properties::Tags(tags) = parts(f).0 else { return None };
        if !alloc::sync::Arc::ptr_eq(table, tags.table()) {
            return None;
        }
        let value = tags
            .pairs()
            .rev()
            .find_map(|(k, v)| {
                let v = v as usize;
                (v < missing && slots.get(k as usize) == Some(&true)).then_some(v)
            })
            .unwrap_or(missing);
        if seen[value] == usize::MAX {
            seen[value] = first.len();
            first.push(i);
        }
        ids.push(seen[value]);
        // Require at least a quarter of the sample to reuse an earlier input.
        if ids.len() == PREFIX && first.len() > PREFIX * 3 / 4 {
            return None;
        }
    }
    Some((ids, first))
}

fn classify<T>(
    features: &[T],
    parts: &impl Fn(&T) -> (&Properties, GeometryType),
    info: &FilterInputs,
    width: usize,
    grouped: bool,
) -> Option<(Vec<usize>, Vec<usize>)> {
    if features.len() < 2 {
        return None;
    }
    if matches!(parts(&features[0]).0, Properties::Tags(_)) {
        // Prefer the grouped scan when available so it can reuse rows across tiles.
        if grouped || info.geometry_type {
            return None;
        }
        let [key] = info.properties.as_slice() else { return None };
        return classify_tags(features, parts, key);
    }

    // Object-backed inputs have no shared dictionary. Preserve missing vs null
    // and signed zeros while interning scalars locally.
    #[derive(Hash, PartialEq, Eq)]
    enum Scalar<'a> {
        Null,
        Bool(bool),
        Number(u64),
        String(&'a str),
    }
    let mut seen = HashMap::default();
    let mut values = HashMap::default();
    let mut ids = Vec::with_capacity(features.len());
    let mut first = Vec::new();
    for (i, f) in features.iter().enumerate() {
        let (Properties::Object(o), k) = parts(f) else { return None };
        let mut key = [u32::MAX; MAX_KEYS + 1];
        for (word, name) in key.iter_mut().zip(&info.properties) {
            let scalar = match o.get(name) {
                None => continue,
                Some(Value::Null) => Scalar::Null,
                Some(Value::Bool(b)) => Scalar::Bool(*b),
                Some(Value::Number(n)) => Scalar::Number(n.to_bits()),
                Some(Value::String(s)) => Scalar::String(s),
                _ => return None,
            };
            let next = u32::try_from(values.len()).ok()?;
            if next == u32::MAX {
                return None;
            }
            *word = *values.entry(scalar).or_insert(next);
        }
        if info.geometry_type {
            key[MAX_KEYS] = k as u32;
        }
        ids.push(*seen.entry(key).or_insert_with(|| {
            first.push(i);
            first.len() - 1
        }));
        if ids.len() == SAMPLE && (SAMPLE - seen.len()) * 4 * width < SAMPLE {
            return None;
        }
    }
    (first.len() < ids.len()).then_some((ids, first))
}
