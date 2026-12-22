//! Per-scan reuse across tile dictionaries. Store only scalar paint and owned
//! key bytes so a cache entry never keeps an entire tile or shared string alive.
use crate::{TagTable, TagValue, Value};
use alloc::{boxed::Box, vec::Vec};
use core::mem::size_of_val;

pub(super) struct Rows {
    pub layers: Box<[usize]>,
    pub values: Box<[Value]>,
}

#[allow(clippy::disallowed_types, reason = "Need hashbrown::HashMap::allocation_size() with explicit KeyState")]
type Entries = hashbrown::HashMap<Box<[u8]>, Rows, crate::hash::KeyState>;

pub(super) struct TileCache {
    entries: Entries,
    budget: usize,
    payload: usize,
    zooms: Option<[u64; 2]>,
    full: bool,
}

impl TileCache {
    pub fn new(budget: usize) -> Self {
        Self { entries: Entries::default(), budget, payload: 0, zooms: None, full: false }
    }

    pub fn prepare(&mut self, display: f64, filter: f64) {
        let zooms = [display.to_bits(), filter.to_bits()];
        if self.zooms.replace(zooms) != Some(zooms) {
            self.entries.clear();
            self.payload = 0;
            self.full = false;
        }
    }

    // Encode the last valid value for each property in plan order. Distinguish
    // absence from null, preserve signed zero and delimit adjacent strings.
    pub fn key(&self, out: &mut Vec<u8>, geometry: u16, ids: &[u16], table: &TagTable) -> bool {
        if self.budget == 0 {
            return false;
        }
        out.clear();
        out.extend_from_slice(&geometry.to_le_bytes());
        for &id in ids {
            if id == 0 {
                out.push(0);
                continue;
            }
            match &table.values[id as usize - 1] {
                TagValue::Null => out.push(1),
                TagValue::Bool(b) => out.push(2 + u8::from(*b)),
                TagValue::Number(n) => {
                    out.push(4);
                    out.extend_from_slice(&n.to_le_bytes());
                }
                TagValue::String(s) => {
                    if s.len() > self.budget.saturating_sub(out.len()) {
                        return false;
                    }
                    out.push(5);
                    out.extend_from_slice(s.as_bytes());
                    out.push(0xff); // Never part of UTF-8.
                }
                TagValue::Other(_) => return false,
            }
        }
        true
    }

    pub fn get(&self, key: &[u8]) -> Option<&Rows> {
        self.entries.get(key)
    }

    pub fn insert(&mut self, key: &[u8], layers: &[usize], values: &[Value]) {
        if self.full || !values.iter().all(|v| matches!(v, Value::Number(_) | Value::Color(_) | Value::Null)) {
            return;
        }
        // Charge each retained Arc independently, including strong and weak counts
        // and any padding before the payload. Shared colors may be overcounted.
        let color_layout = core::alloc::Layout::new::<[core::sync::atomic::AtomicUsize; 2]>()
            .extend(core::alloc::Layout::new::<crate::color::Color>())
            .unwrap()
            .0
            .pad_to_align();
        let color_bytes = values.iter().filter(|v| matches!(v, Value::Color(_))).count() * color_layout.size();
        let bytes = key.len() + size_of_val(layers) + size_of_val(values) + color_bytes;
        let available = self.budget - self.payload;
        if bytes > available - self.entries.allocation_size() {
            return;
        }
        if self.entries.len() == self.entries.capacity() {
            // Check the allocation before replacing the table. Once full, keep
            // serving existing entries instead of flushing the working set.
            let mut next = Entries::with_capacity_and_hasher(self.entries.len() + 1, Default::default());
            if next.allocation_size() > available - bytes {
                self.full = true;
                return;
            }
            next.extend(self.entries.drain());
            self.entries = next;
        }
        self.entries.insert(key.into(), Rows { layers: layers.into(), values: values.into() });
        self.payload += bytes;
        debug_assert!(self.payload + self.entries.allocation_size() <= self.budget);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn retained_allocations_fit_the_budget_even_at_table_growth() {
        for budget in [0, 1, 256, 1024, 8192, 256 * 1024] {
            let mut cache = TileCache::new(budget);
            assert_eq!(cache.entries.allocation_size(), 0);
            cache.prepare(12., 10.);
            for i in 0..5000usize {
                cache.insert(&i.to_le_bytes(), &[i], &[Value::Number(i as f64)]);
            }
            let retained = cache.entries.allocation_size()
                + cache
                    .entries
                    .iter()
                    .map(|(k, r)| k.len() + size_of_val(&*r.layers) + size_of_val(&*r.values))
                    .sum::<usize>();
            assert!(retained <= budget);
            if budget >= 1024 {
                assert_eq!(&*cache.get(&0usize.to_le_bytes()).unwrap().layers, &[0]);
            }
            cache.prepare(12., 11.);
            assert!(cache.entries.is_empty());
            assert_eq!(cache.payload, 0);
        }
    }

    #[test]
    fn retained_color_includes_both_arc_counters() {
        let values = [Value::color(crate::color::Color::BLACK)];
        let mut cache = TileCache::new(1024);
        cache.insert(b"k", &[0], &values);
        let budget = cache.entries.allocation_size()
            + 1
            + size_of::<usize>()
            + size_of_val(&values)
            + size_of::<crate::color::Color>()
            + 2 * size_of::<usize>();
        assert_eq!(cache.payload + cache.entries.allocation_size(), budget);
        let mut tight = TileCache::new(budget - 1);
        tight.insert(b"k", &[0], &values);
        assert!(tight.entries.is_empty());
    }

    #[test]
    fn typed_keys_are_unambiguous() {
        let cache = TileCache::new(1024);
        let table = TagTable::new(
            vec![],
            vec![
                Value::Null,
                Value::Bool(false),
                Value::Number(0.),
                Value::Number(-0.),
                Value::from("0"),
                Value::from("a"),
                Value::from("ab"),
                Value::from("bc"),
                Value::from("c"),
            ],
            vec![],
        );
        let mut keys = alloc::collections::BTreeSet::new();
        for ids in [[0, 0], [1, 0], [2, 0], [3, 0], [4, 0], [5, 0], [6, 8], [7, 9]] {
            let mut key = Vec::new();
            assert!(cache.key(&mut key, 1, &ids, &table));
            assert!(keys.insert(key));
        }
    }
}
