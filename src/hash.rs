//! The default fixed seed keeps iteration reproducible within a given build.
//! Native services can opt into the standard library's randomized hashing.

use core::hash::{BuildHasher, Hasher};

#[cfg(not(feature = "std"))]
use hashbrown as tables;
#[cfg(feature = "std")]
use std::collections as tables;
pub(crate) use tables::hash_map::Entry;

#[cfg(not(feature = "randomized-hash"))]
pub type KeyState = foldhash::fast::FixedState;

// ObjectKey and feature property indexes precompute hashes independently of
// the destination table, sometimes on another thread. All builders in this
// process must agree, so take one RandomState and reuse it across builders.
#[cfg(feature = "randomized-hash")]
#[derive(Clone, Debug, Default)]
pub struct KeyState {}

#[cfg(feature = "randomized-hash")]
#[allow(clippy::disallowed_types, reason = "RandomState is confined to the opt-in KeyState implementation")]
impl BuildHasher for KeyState {
    type Hasher = <std::hash::RandomState as BuildHasher>::Hasher;

    fn build_hasher(&self) -> Self::Hasher {
        static STATE: std::sync::LazyLock<std::hash::RandomState> =
            std::sync::LazyLock::new(std::hash::RandomState::new);
        STATE.build_hasher()
    }
}

pub type KeyHasher = <KeyState as BuildHasher>::Hasher;
// Only expose collections with an explicit hash builder to the rest of the crate.
#[allow(clippy::disallowed_types, reason = "Supply the VM hash builder here")]
pub type HashMap<K, V> = tables::HashMap<K, V, KeyState>;
#[allow(clippy::disallowed_types, reason = "Supply the VM hash builder here")]
pub type HashSet<K> = tables::HashSet<K, KeyState>;
#[allow(clippy::disallowed_types, reason = "Supply the VM hash builder here")]
pub type IndexMap<K, V> = indexmap::IndexMap<K, V, KeyState>;

pub(crate) fn key_hasher() -> KeyHasher {
    KeyState::default().build_hasher()
}

/// Keys for numeric equality only. Bit-exact caches must preserve signed zero.
pub(crate) fn number_key(n: f64) -> u64 {
    if n == 0.0 { 0 } else { n.to_bits() }
}

/// Hash a JSON value so that values equal by `serde_json`, or by stricter syntactic equality,
/// hash equally. Unlike `serde_json`'s own `Hash`, objects are combined without sorting their keys.
pub(crate) fn hash_json<H: Hasher>(value: &serde_json::Value, state: &mut H) {
    use serde_json::Value as J;
    match value {
        J::Null => state.write_u8(0),
        J::Bool(b) => state.write_u8(1 + u8::from(*b)),
        // Integers and floats are never equal in serde_json, and 0 equals -0.
        J::Number(n) => match (n.as_u64(), n.as_i64()) {
            _ if n.is_f64() => state.write_u64(number_key(n.as_f64().unwrap_or_default()) ^ 3),
            (Some(u), _) => state.write_u64(u),
            (None, Some(i)) => state.write_u64(i as u64 ^ 4),
            (None, None) => state.write_u8(5),
        },
        J::String(s) => {
            state.write(s.as_bytes());
            state.write_u8(0xff);
        }
        J::Array(items) => {
            state.write_usize(items.len());
            for item in items {
                hash_json(item, state);
            }
        }
        // Object equality ignores the order of keys, so sum independent entry hashes.
        J::Object(map) => {
            let sum = map.iter().fold(0u64, |sum, (key, value)| {
                let mut entry = key_hasher();
                entry.write(key.as_bytes());
                entry.write_u8(0xff);
                hash_json(value, &mut entry);
                sum.wrapping_add(entry.finish())
            });
            state.write_usize(map.len() ^ 6);
            state.write_u64(sum);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{hash_json, key_hasher};
    use core::hash::Hasher;
    use serde_json::json;

    #[cfg(all(feature = "randomized-hash", not(target_arch = "wasm32")))]
    #[test]
    fn precomputed_keys_agree_across_builders_and_threads() {
        use core::hash::BuildHasher;
        let hash = || super::KeyState::default().hash_one("class");
        let local = hash();
        assert_eq!(local, std::thread::spawn(hash).join().unwrap());
        assert_eq!(local, super::HashMap::<&str, u32>::default().hasher().hash_one("class"));
    }

    fn hash(value: &serde_json::Value) -> u64 {
        let mut state = key_hasher();
        hash_json(value, &mut state);
        state.finish()
    }

    #[test]
    fn json_values_equal_by_serde_hash_equally() {
        let a: serde_json::Value = serde_json::from_str(r#"{"a": 0.0, "b": [1, "x"]}"#).unwrap();
        let b: serde_json::Value = serde_json::from_str(r#"{"b": [1, "x"], "a": -0.0}"#).unwrap();
        assert_eq!(a, b);
        assert_eq!(hash(&a), hash(&b));
        // Integers and floats differ in serde_json and may hash apart.
        assert_ne!(json!(1), json!(1.0));
    }

    #[test]
    fn json_hash_reads_the_whole_value() {
        let long = |last: u32| json!((0..200).map(|i| if i == 199 { last } else { i }).collect::<Vec<_>>());
        assert_ne!(hash(&long(1)), hash(&long(2)));
        assert_ne!(hash(&json!({"a": 1, "b": 2})), hash(&json!({"a": 2, "b": 1})));
    }
}
