use super::Value;
use crate::hash::IndexMap;
use alloc::sync::Arc;
use core::fmt;

/// An insertion-ordered set of named values for feature properties and state.
///
/// Replacing a value keeps the key in its original position. Expressions can
/// observe that order when converting an object to a string.
///
/// ```
/// use ml_style_vm::{Object, Value};
///
/// let mut props = Object::new();
/// props.insert("width".into(), Value::Number(4.0));
/// assert_eq!(props.get("width").and_then(Value::as_f64), Some(4.0));
/// ```
#[derive(Clone, Default)]
pub struct Object(pub(super) IndexMap<Arc<str>, Value>);

// Object maps all use the same fixed hash builder. Keep the original
// name for the equality check and rebuild the hash on archive load.
#[derive(Debug)]
pub(crate) struct ObjectKey {
    name: Arc<str>,
    hash: u64,
}

impl ObjectKey {
    pub(crate) fn new(name: Arc<str>) -> Self {
        use core::hash::BuildHasher;
        Self { hash: crate::hash::KeyState::default().hash_one(name.as_ref()), name }
    }

    pub(crate) fn name(&self) -> &str {
        &self.name
    }

    pub(crate) fn lookup<'a>(&self, object: &'a Object) -> Option<&'a Value> {
        use indexmap::map::RawEntryApiV1;
        object.0.raw_entry_v1().from_key_hashed_nocheck(self.hash, self.name()).map(|(_, value)| value)
    }
}

#[cfg(feature = "archive")]
impl crate::archive::Wire for ObjectKey {
    fn put(&self, w: &mut crate::archive::Writer) -> crate::archive::Result<()> {
        w.put(&self.name)
    }

    fn get(r: &mut crate::archive::Reader<'_>) -> crate::archive::Result<Self> {
        Ok(Self::new(r.get()?))
    }
}

impl Object {
    /// Create an empty object.
    pub fn new() -> Self {
        Self::default()
    }

    /// Reserve space for the given number of properties.
    pub fn with_capacity(capacity: usize) -> Self {
        Self(IndexMap::with_capacity_and_hasher(capacity, Default::default()))
    }

    /// Number of properties, including null values.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the object has no properties.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Borrow a property by name.
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0.get(key)
    }

    /// Borrow a property for modification.
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.0.get_mut(key)
    }

    /// Check for a key even if its value is null.
    pub fn contains_key(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// Return the previous value, if present.
    pub fn insert(&mut self, key: Arc<str>, value: Value) -> Option<Value> {
        self.0.insert(key, value)
    }

    /// Remove a field without reordering the remaining fields.
    pub fn remove(&mut self, key: &str) -> Option<Value> {
        self.0.shift_remove(key)
    }

    /// Iterate over borrowed key and value pairs.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&Arc<str>, &Value)> {
        self.0.iter()
    }

    /// Iterate over borrowed property values.
    pub fn values(&self) -> impl ExactSizeIterator<Item = &Value> {
        self.0.values()
    }

    /// Deep structural equality for cache and state diffing.
    ///
    /// Two objects are structurally equal when they have the same keys in the same
    /// insertion order and every corresponding value satisfies [`Value::structural_eq`].
    pub fn structural_eq(&self, other: &Self) -> bool {
        super::StructuralEq::default().objects(self, other)
    }

    /// Compare two objects for cache invalidation, using [`Value::cache_eq`] for each entry.
    ///
    /// Unlike [`Self::structural_eq`], nested arrays and objects must share storage (`Arc::ptr_eq`)
    /// and key insertion order is ignored, matching [`crate::GlobalState::cache_eq`].
    pub fn cache_eq(&self, other: &Self) -> bool {
        self.len() == other.len() && self.iter().all(|(k, v)| other.get(k.as_ref()).is_some_and(|w| v.cache_eq(w)))
    }
}

impl fmt::Debug for Object {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromIterator<(Arc<str>, Value)> for Object {
    fn from_iter<I: IntoIterator<Item = (Arc<str>, Value)>>(entries: I) -> Self {
        Self(entries.into_iter().collect())
    }
}

impl core::ops::Index<&str> for Object {
    type Output = Value;

    /// # Panics
    /// Panics if the key is absent. Use [Object::get] for optional properties.
    fn index(&self, key: &str) -> &Value {
        &self.0[key]
    }
}

#[cfg(feature = "archive")]
wrapper!(Object);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prehashed_lookup_still_checks_the_field_name() {
        let mut object = Object::new();
        for name in ["name", "name:ja", "name:en", "山", ""] {
            object.insert(name.into(), Value::from(name));
        }
        for name in ["name", "name:ja", "name:en", "山", ""] {
            assert_eq!(ObjectKey::new(name.into()).lookup(&object).and_then(Value::as_str), Some(name));
        }
        let collision = ObjectKey { name: "missing".into(), hash: ObjectKey::new("name".into()).hash };
        assert!(collision.lookup(&object).is_none());
    }

    #[test]
    fn cache_eq_ignores_key_order_and_respects_value_cache_semantics() {
        let mut a = Object::new();
        a.insert("x".into(), Value::Number(0.0));
        a.insert("y".into(), Value::from("hi"));
        let mut b = Object::new();
        b.insert("y".into(), Value::from("hi"));
        b.insert("x".into(), Value::Number(0.0));
        assert!(a.cache_eq(&b));
        assert!(!a.structural_eq(&b));

        // Signed zero is distinguished for cache invalidation.
        b.insert("x".into(), Value::Number(-0.0));
        assert!(!a.cache_eq(&b));

        // Nested arrays require shared identity (Arc::ptr_eq).
        let shared = Value::Array(Arc::from([Value::Number(1.0)]));
        let distinct = Value::Array(Arc::from([Value::Number(1.0)]));
        let mut c = Object::new();
        c.insert("arr".into(), shared.clone());
        let mut d = Object::new();
        d.insert("arr".into(), shared);
        assert!(c.cache_eq(&d));
        d.insert("arr".into(), distinct);
        assert!(!c.cache_eq(&d));
    }
}
