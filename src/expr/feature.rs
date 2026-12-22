//! Feature data and shared vector tile dictionaries.

use crate::{Object, Value, geometry};
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;

/// Tile containing the input geometry, before overscaling or world wrapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CanonicalTileId {
    /// Canonical zoom level.
    pub z: u8,
    /// Tile column counted from the west.
    pub x: u32,
    /// Tile row counted from the north.
    pub y: u32,
}

/// The geometry type of a feature, numbered as in the Mapbox Vector Tile specification.
/// `geometry-type` and legacy `$type` filters read it by name. GeoJSON multi-part
/// geometries use the type of their parts, as in tiled GeoJSON sources.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum GeometryType {
    /// Unspecified geometry in a vector tile.
    Unknown = 0,
    /// A point or collection of points.
    Point = 1,
    /// One or more lines.
    LineString = 2,
    /// One or more polygons.
    Polygon = 3,
}

impl GeometryType {
    /// Read a vector tile geometry type. Codes outside the specification return None.
    pub fn from_mvt(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Unknown),
            1 => Some(Self::Point),
            2 => Some(Self::LineString),
            3 => Some(Self::Polygon),
            _ => None,
        }
    }

    /// The name returned by `geometry-type`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::Point => "Point",
            Self::LineString => "LineString",
            Self::Polygon => "Polygon",
        }
    }
}

impl core::fmt::Display for GeometryType {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A feature to evaluate. Start from [`Feature::new`] and chain the `with_` methods.
#[derive(Debug, Clone, Default)]
#[non_exhaustive]
#[must_use]
pub struct Feature {
    /// Identifier returned by the `id` expression.
    pub id: Option<Value>,
    /// Without a geometry type, `geometry-type` returns null.
    pub geometry_type: Option<GeometryType>,
    /// Attributes exposed to property lookups.
    pub properties: Properties,
    /// Tile coordinates in an extent of 8192. Use [`Feature::with_tile_geometry`]
    /// to supply coordinates in the source layer's extent.
    pub(crate) geometry: Option<Vec<Vec<[f64; 2]>>>,
    pub(crate) geometry_tile: Option<CanonicalTileId>,
}

/// Borrowed input for a [property scan](crate::plan::PropertyScan::evaluate_parts).
/// Use a full [Feature] when an expression needs coordinates.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub struct FeatureParts<'a> {
    /// Object attributes or a range of tags in a shared dictionary.
    pub properties: &'a Properties,
    /// Geometry kind for `geometry-type`, if known.
    pub geometry_type: Option<GeometryType>,
    /// Feature identifier, independent of the attribute dictionary.
    pub id: Option<PropertyRef<'a>>,
}

impl<'a> FeatureParts<'a> {
    /// Borrow properties without a geometry type or identifier.
    pub fn new(properties: &'a Properties) -> Self {
        Self { properties, geometry_type: None, id: None }
    }

    /// Set the geometry kind read by `geometry-type`.
    pub fn with_geometry_type(mut self, geometry_type: impl Into<Option<GeometryType>>) -> Self {
        self.geometry_type = geometry_type.into();
        self
    }

    /// Set the identifier read by `id`.
    pub fn with_id(mut self, id: impl Into<Option<PropertyRef<'a>>>) -> Self {
        self.id = id.into();
        self
    }
}

/// Feature attributes stored in an object or as pairs of indices into a shared tile dictionary.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum Properties {
    /// A shared dictionary of feature attributes.
    Object(Arc<Object>),
    /// One feature in a shared tile dictionary.
    Tags(TagRange),
}

/// Compact dictionary entry. MVT scalars are stored inline. Other expression
/// values are shared so a color or array does not inflate every dictionary slot.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub enum TagValue {
    /// An explicit null, distinct from a missing key.
    Null,
    /// A boolean attribute.
    Bool(bool),
    /// A number in the style evaluator's numeric domain.
    Number(f64),
    /// A shared string.
    String(Arc<str>),
    /// A non-MVT expression value.
    Other(Arc<Value>),
}

/// Text from a shared value or a borrowed input buffer. Reading either is allocation-free.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum PropertyString<'a> {
    /// Retain the existing allocation when converted to an owned value.
    Shared(&'a Arc<str>),
    /// Copy only if an owned value is needed.
    Borrowed(&'a str),
}

impl<'a> PropertyString<'a> {
    /// View the text for the lifetime of the original input.
    pub fn as_str(self) -> &'a str {
        match self {
            Self::Shared(s) => s,
            Self::Borrowed(s) => s,
        }
    }

    /// Retain a shared string or copy a borrowed slice.
    pub fn to_shared(self) -> Arc<str> {
        match self {
            Self::Shared(s) => s.clone(),
            Self::Borrowed(s) => Arc::from(s),
        }
    }
}

impl core::ops::Deref for PropertyString<'_> {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl<'a> From<&'a str> for PropertyRef<'a> {
    fn from(s: &'a str) -> Self {
        Self::String(PropertyString::Borrowed(s))
    }
}

/// A property borrowed from either an object or a tile dictionary.
/// Reading a string does not increment its reference count. Use
/// [Self::to_value] when the result must outlive the feature.
#[derive(Clone, Copy, Debug)]
#[non_exhaustive]
pub enum PropertyRef<'a> {
    /// An explicit null.
    Null,
    /// Boolean value.
    Bool(bool),
    /// Numeric value.
    Number(f64),
    /// Text borrowed from a shared string or input buffer.
    String(PropertyString<'a>),
    /// A non-scalar expression value.
    Other(&'a Value),
}

impl From<Value> for TagValue {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(b),
            Value::Number(n) => Self::Number(n),
            Value::String(s) => Self::String(s),
            v => Self::Other(Arc::new(v)),
        }
    }
}

impl TagValue {
    /// Read an entry without cloning it.
    #[inline]
    pub fn as_property_ref(&self) -> PropertyRef<'_> {
        match self {
            Self::Null => PropertyRef::Null,
            Self::Bool(b) => PropertyRef::Bool(*b),
            Self::Number(n) => PropertyRef::Number(*n),
            Self::String(s) => PropertyRef::String(PropertyString::Shared(s)),
            Self::Other(v) => PropertyRef::from(&**v),
        }
    }
}

impl<'a> From<&'a Value> for PropertyRef<'a> {
    #[inline]
    fn from(value: &'a Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Bool(b) => Self::Bool(*b),
            Value::Number(n) => Self::Number(*n),
            Value::String(s) => Self::String(PropertyString::Shared(s)),
            v => Self::Other(v),
        }
    }
}

/// Owned hash key for strict equality of scalar properties.
/// Build keys with [`PropertyRef::equality_key`]. Equal keys can represent
/// different inputs to arithmetic, so keep the original values for memoization.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EqualityKey(ScalarKey);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ScalarKey {
    Null,
    Boolean(bool),
    Number(u64),
    String(Arc<str>),
}

impl<'a> PropertyRef<'a> {
    /// Build a key for [`Value::strict_eq`] comparisons of null, booleans,
    /// numbers and strings. Signed zeros share a key. NaN and non-scalar
    /// values return `None`. Fall back to ordinary evaluation for unsupported
    /// literals. Two absent keys do not imply equality.
    ///
    /// For a filter's `get` comparison, map a missing property to [`Self::Null`]
    /// before calling this method. Preserve presence separately for `has`.
    pub fn equality_key(self) -> Option<EqualityKey> {
        Some(EqualityKey(match self {
            Self::Null => ScalarKey::Null,
            Self::Bool(b) => ScalarKey::Boolean(b),
            Self::Number(n) if !n.is_nan() => ScalarKey::Number(crate::hash::number_key(n)),
            Self::String(s) => ScalarKey::String(s.to_shared()),
            _ => return None,
        }))
    }

    /// Own the value, retaining shared strings and arrays.
    pub fn to_value(self) -> Value {
        match self {
            Self::Null => Value::Null,
            Self::Bool(b) => Value::Bool(b),
            Self::Number(n) => Value::Number(n),
            Self::String(s) => Value::String(s.to_shared()),
            Self::Other(v) => v.clone(),
        }
    }
    /// Read a string without coercion.
    pub fn as_str(self) -> Option<&'a str> {
        if let Self::String(s) = self { Some(s.as_str()) } else { None }
    }
    /// Read a number without coercion.
    pub fn as_f64(self) -> Option<f64> {
        if let Self::Number(n) = self { Some(n) } else { None }
    }
    /// Convert to text using style expression semantics.
    pub fn to_js_string(self) -> String {
        match self {
            Self::String(s) => s.to_string(),
            Self::Other(v) => v.to_js_string(),
            _ => self.to_value().to_js_string(),
        }
    }
    pub(crate) fn sequence_length(self) -> Option<usize> {
        match self {
            Self::String(s) => Some(s.chars().count()),
            Self::Other(v) => v.sequence_length(),
            _ => None,
        }
    }

    pub(crate) fn to_js_number(self) -> f64 {
        match self {
            Self::String(s) => crate::value::js_string_to_number(&s),
            Self::Other(v) => v.to_js_number(),
            _ => self.to_value().to_js_number(),
        }
    }

    pub(crate) fn strict_eq(self, value: &Value) -> bool {
        match self {
            Self::String(s) => value.as_str() == Some(&s),
            Self::Other(v) => v.strict_eq(value),
            _ => self.to_value().strict_eq(value),
        }
    }

    pub(crate) fn try_append_text(self, out: &mut String, limit: usize) -> Option<()> {
        match self {
            Self::String(s) => {
                if out.len().checked_add(s.len())? > limit {
                    return None;
                }
                out.push_str(&s);
                Some(())
            }
            Self::Other(v) => v.try_append_text(out, limit),
            _ => self.to_value().try_append_text(out, limit),
        }
    }
}

/// A feature's tags in a shared [TagTable]. Reversed or out-of-bounds
/// ranges expose no properties. A trailing unpaired index is ignored.
#[derive(Debug, Clone)]
pub struct TagRange {
    pub(crate) table: Arc<TagTable>,
    pub(crate) start: u32,
    pub(crate) end: u32,
}

impl TagRange {
    /// Select a half-open range in the flat input to [TagTable::from_tags].
    /// Offsets count individual indices, so `0..2` selects the first pair.
    pub fn new(table: Arc<TagTable>, tags: core::ops::Range<u32>) -> Self {
        Self { table, start: tags.start, end: tags.end }
    }

    /// The shared dictionary used to resolve the indices in [Self::pairs].
    pub fn table(&self) -> &Arc<TagTable> {
        &self.table
    }

    /// Key and value indices in tag order, including repeated keys and indices
    /// outside the dictionary. [Properties::get] reads the last valid pair for a key.
    pub fn pairs(&self) -> impl DoubleEndedIterator<Item = (u32, u32)> + ExactSizeIterator + Clone + '_ {
        self.raw_pairs().iter().map(|&[k, v]| (k, v))
    }

    pub(crate) fn raw_pairs(&self) -> &[[u32; 2]] {
        self.table.pairs(self.start, self.end).unwrap_or_default()
    }

    fn get(&self, key: &str) -> Option<&TagValue> {
        let table = self.table();
        let index =
            table.last_value_index(self.raw_pairs(), |k| table.keys.get(k).is_some_and(|name| name.as_ref() == key))?;
        Some(&table.values[index])
    }
}

/// Shared dictionary and flat tag storage for an MVT layer.
///
/// ```
/// use ml_style_vm::{Properties, TagTable, TagValue};
/// let table = TagTable::from_tags(
///     vec!["class".into()],
///     vec![TagValue::String("road".into())],
///     vec![0, 0],
/// );
/// let props = Properties::tags(table.into(), 0..2);
/// let class = props.get("class").unwrap();
/// assert_eq!(class.as_str(), Some("road"));
/// assert_eq!(class.to_value().as_str(), Some("road"));
/// ```
#[derive(Debug, Default)]
pub struct TagTable {
    pub(crate) keys: Vec<Arc<str>>,
    pub(crate) values: Vec<TagValue>,
    pub(crate) tags: Vec<u32>,
    pub(crate) key_index: Option<alloc::boxed::Box<[u16]>>,
}

impl TagTable {
    /// Compact an existing value dictionary and take ownership of its flat tag pairs.
    /// Use [Self::from_tags] to construct compact entries directly.
    /// Indices and feature ranges are checked when attributes are read.
    pub fn new(keys: Vec<Arc<str>>, values: Vec<Value>, tags: Vec<u32>) -> Self {
        Self::from_tags(keys, values.into_iter().map(TagValue::from).collect(), tags)
    }

    /// Take compact entries directly from a tile decoder without building a
    /// temporary dictionary of full [Value]s.
    pub fn from_tags(keys: Vec<Arc<str>>, values: Vec<TagValue>, tags: Vec<u32>) -> Self {
        Self { keys, values, tags, key_index: None }
    }

    /// Prepare a shared name index for repeated scans of a wide layer dictionary.
    /// Build before sharing the table. This trades up to 6 bytes per key for
    /// faster binding across programs. Small and oversized dictionaries use
    /// the normal scan, as do tables constructed without this call.
    pub fn with_key_index(mut self) -> Self {
        let n = self.keys.len();
        if (64..=1024).contains(&n) && self.key_index.is_none() {
            let buckets = n.next_power_of_two();
            let mut index = alloc::vec![u16::MAX; buckets + n].into_boxed_slice();
            for (i, key) in self.keys.iter().enumerate() {
                let bucket = Self::bucket(key, buckets);
                index[buckets + i] = index[bucket];
                index[bucket] = i as u16;
            }
            self.key_index = Some(index);
        }
        self
    }

    fn bucket(name: &str, buckets: usize) -> usize {
        use core::hash::BuildHasher;
        crate::hash::KeyState::default().hash_one(name) as usize & (buckets - 1)
    }

    // Dictionary indices are shared, but each program numbers its slots
    // independently. Include every duplicate so tag order still decides.
    pub(crate) fn bind_indexed<'a, T: Copy>(
        &self,
        slots: &mut Vec<T>,
        missing: T,
        requested: impl Iterator<Item = (&'a str, T)>,
        count: usize,
    ) -> bool {
        let Some(index) = &self.key_index else { return false };
        let n = self.keys.len();
        if count > n / 8 || count == 0 {
            return false;
        }
        let buckets = index.len() - n;
        slots.clear();
        slots.resize(n, missing);
        for (name, slot) in requested {
            let mut id = index[Self::bucket(name, buckets)];
            while id != u16::MAX {
                let i = id as usize;
                if self.keys[i].as_ref() == name {
                    slots[i] = slot;
                }
                id = index[buckets + i];
            }
        }
        true
    }

    /// Property names in dictionary order, including duplicates.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &str> + DoubleEndedIterator + Clone {
        self.keys.iter().map(AsRef::as_ref)
    }

    /// Look up a name by dictionary index.
    pub fn key(&self, index: u32) -> Option<&str> {
        self.keys.get(index as usize).map(AsRef::as_ref)
    }

    /// Values in dictionary order.
    pub fn values(&self) -> impl ExactSizeIterator<Item = PropertyRef<'_>> + DoubleEndedIterator + Clone {
        self.values.iter().map(TagValue::as_property_ref)
    }

    /// Look up a value by dictionary index without retaining it.
    pub fn value(&self, index: u32) -> Option<PropertyRef<'_>> {
        self.values.get(index as usize).map(TagValue::as_property_ref)
    }

    // Scan backwards for a single key. A later invalid value cannot shadow
    // a valid pair, including when several key IDs share the same name.
    #[inline]
    pub(crate) fn last_value_index(&self, tags: &[[u32; 2]], matches: impl Fn(usize) -> bool) -> Option<usize> {
        tags.iter().rev().find_map(|&[k, v]| {
            let value = v as usize;
            (matches(k as usize) && value < self.values.len()).then_some(value)
        })
    }

    // For multiple slots, visit valid pairs in tag order. Assigning each
    // slot on every visit gives the same result as last_value_index.
    #[inline]
    pub(crate) fn visit_bound_pairs(
        &self,
        tags: &[[u32; 2]],
        slots: &[Option<usize>],
        mut visit: impl FnMut(usize, u32),
    ) {
        for &[k, v] in tags {
            if let Some(&Some(slot)) = slots.get(k as usize)
                && (v as usize) < self.values.len()
            {
                visit(slot, v);
            }
        }
    }

    #[inline]
    pub(crate) fn pairs(&self, start: u32, end: u32) -> Option<&[[u32; 2]]> {
        let range = self.tags.get(start as usize..end as usize)?;
        Some(range.as_chunks::<2>().0)
    }
}

impl Feature {
    /// Create a feature from object or tile properties.
    pub fn new(properties: Properties) -> Self {
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.owned_features += 1);
        Self { properties, ..Self::default() }
    }

    /// Create a feature from an attribute dictionary, such as the object in a
    /// [`Value::Object`] returned by [`Value::from_json`].
    pub fn from_properties(properties: impl Into<Arc<Object>>) -> Self {
        Self::new(Properties::Object(properties.into()))
    }

    /// Set the feature identifier.
    pub fn with_id(mut self, id: Value) -> Self {
        self.id = Some(id);
        self
    }

    /// Set the type used by `geometry-type` expressions and legacy `$type` filters.
    /// This leaves the coordinates unchanged. Supply them separately with [Self::with_geometry].
    pub fn with_geometry_type(mut self, geometry_type: GeometryType) -> Self {
        self.geometry_type = Some(geometry_type);
        self
    }

    /// Coordinates in an extent of 8192, grouped by point, line or ring.
    pub fn geometry(&self) -> Option<&[Vec<[f64; 2]>]> {
        self.geometry.as_deref()
    }

    /// Tile bound to the coordinates by the GeoJSON or tile input builder.
    pub fn geometry_tile(&self) -> Option<CanonicalTileId> {
        self.geometry_tile
    }

    /// Set points, lines or rings already expressed in an extent of 8192.
    /// This clears any bound tile and uses [crate::EvalContext::with_canonical] for spatial operators.
    pub fn with_geometry(mut self, geometry: Vec<Vec<[f64; 2]>>) -> Self {
        self.geometry = Some(geometry);
        self.geometry_tile = None;
        self
    }

    /// Set tile coordinates in the source layer's extent. Convert in place once,
    /// without rounding fractional coordinates or clipping buffered geometry.
    /// The supplied tile takes precedence over the evaluation context.
    pub fn with_tile_geometry(
        self,
        mut geometry: Vec<Vec<[f64; 2]>>,
        extent: core::num::NonZeroU32,
        tile: CanonicalTileId,
    ) -> Self {
        let scale = geometry::EXTENT / f64::from(extent.get());
        if scale != 1.0 {
            for [x, y] in geometry.iter_mut().flatten() {
                *x *= scale;
                *y *= scale;
            }
        }
        self.with_projected_geometry(geometry, tile)
    }

    pub(crate) fn with_projected_geometry(mut self, geometry: Vec<Vec<[f64; 2]>>, tile: CanonicalTileId) -> Self {
        self.geometry = Some(geometry);
        self.geometry_tile = Some(tile);
        self
    }
}

impl Default for Properties {
    fn default() -> Self {
        Properties::Object(Arc::default())
    }
}

impl Properties {
    /// Select a feature's tags by individual index offsets. See [TagRange::new].
    pub fn tags(table: Arc<TagTable>, tags: core::ops::Range<u32>) -> Self {
        Self::Tags(TagRange::new(table, tags))
    }

    /// Look up a value. For tags, the final valid pair wins and invalid dictionary indices are ignored.
    pub fn get(&self, key: &str) -> Option<PropertyRef<'_>> {
        match self {
            Properties::Object(o) => o.get(key).map(PropertyRef::from),
            Properties::Tags(tags) => tags.get(key).map(TagValue::as_property_ref),
        }
    }

    // Text sections use an empty string for missing and null fields.
    // Leave all other conversions to the expression evaluator.
    pub(crate) fn string_or_empty(&self, key: &crate::value::ObjectKey) -> Option<&str> {
        let value = match self {
            Self::Object(o) if o.len() <= 4 => {
                // A short scan avoids probing the index for a few contiguous entries.
                o.iter().find(|(k, _)| k.as_ref() == key.name()).map(|(_, v)| v)
            }
            Self::Object(o) => key.lookup(o),
            Self::Tags(tags) => match tags.get(key.name()) {
                None | Some(TagValue::Null) => return Some(""),
                Some(TagValue::String(s)) => return Some(s),
                Some(TagValue::Other(v)) => Some(v.as_ref()),
                _ => return None,
            },
        };
        match value {
            None | Some(Value::Null) => Some(""),
            Some(v) => v.as_str(),
        }
    }

    /// Test whether the property exists, including a property with a null value.
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// Share the object or materialize the selected tags into a dictionary.
    pub fn to_object(&self) -> Arc<Object> {
        match self {
            Properties::Object(o) => o.clone(),
            Properties::Tags(crate::TagRange { table, start, end }) => {
                let pairs = table.pairs(*start, *end).unwrap_or_default();
                let capacity = pairs.len().min(table.keys.len());
                let mut object = Object::with_capacity(capacity);
                for &[k, v] in pairs {
                    if let (Some(key), Some(value)) = (table.keys.get(k as usize), table.values.get(v as usize)) {
                        object.insert(key.clone(), value.as_property_ref().to_value());
                    }
                }
                Arc::new(object)
            }
        }
    }
}
