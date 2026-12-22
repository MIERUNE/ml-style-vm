//! Translate MVT dictionary indices into the input slots and string IDs of a compiled program.
//! A combined program shares the translation across its expressions and rebuilds it when the dictionary changes.
use super::{CAP, InputField, InputFrame, InputLayout, encode};
use crate::sync::Mutex;
use crate::{TagTable, hash::HashMap};
use alloc::boxed::Box;
use alloc::sync::{Arc, Weak};
use alloc::vec::Vec;

const UNUSED: u8 = u8::MAX;
// Nonnegative IDs identify literals in the program. An unrecognized string uses -1.
const UNSEEN: i16 = -2;
pub(super) const MAX_KEYS: usize = 1024;
const MAX_VALUES: usize = 2048;

#[cfg(any(test, feature = "internal-testing"))]
thread_local! {
    /// Tile input strategy captured when a program is built. Existing programs keep their strategy.
    pub static STRATEGY: core::cell::Cell<u8> = const { core::cell::Cell::new(3) };
}

#[derive(Default, Debug)]
pub(crate) struct BoundDictionary {
    table: Weak<TagTable>,
    slots: Vec<u8>,
    string_ids: Vec<i16>,
    // Programs that order a property against strings bind here and leave `table` empty, so
    // that `fill` always calls out of line for them and keeps its loop for all other programs.
    ordered_table: Weak<TagTable>,
    // Empty unless the program orders a property against strings. Then one entry per key.
    order_slots: Vec<u8>,
    // String ranks by value index. Ranks are nonnegative, so UNSEEN marks an empty entry.
    ranks: Vec<i16>,
}

#[derive(Debug)]
#[cfg_attr(not(any(test, feature = "internal-testing")), derive(Default))]
pub(super) struct TileBinding {
    current: Mutex<BoundDictionary>,
    #[cfg(any(test, feature = "internal-testing"))]
    strategy: u8,
}

#[cfg(any(test, feature = "internal-testing"))]
impl Default for TileBinding {
    fn default() -> Self {
        Self { current: Mutex::default(), strategy: STRATEGY.get() }
    }
}

// Slot indices are meaningful only for this schema and this MVT dictionary.
pub(super) fn property_slots(schema: &InputLayout, table: &TagTable, slots: &mut Vec<u8>) {
    key_slots(schema, table, slots, |field| match field {
        InputField::Property(name) => Some(name),
        _ => None,
    });
}

fn order_slots(schema: &InputLayout, table: &TagTable, slots: &mut Vec<u8>) {
    key_slots(schema, table, slots, |field| match field {
        InputField::PropertyOrder(name) => Some(name),
        _ => None,
    });
}

fn key_slots(
    schema: &InputLayout,
    table: &TagTable,
    slots: &mut Vec<u8>,
    select: impl Fn(&InputField) -> Option<&Arc<str>> + Clone,
) {
    slots.clear();
    slots.reserve(table.keys.len());
    let requested = schema
        .fields
        .iter()
        .enumerate()
        .filter_map(move |(slot, field)| select(field).map(|name| (name.as_ref(), slot as u8)));
    let property_count = requested.clone().count();
    if table.bind_indexed(slots, UNUSED, requested.clone(), property_count) {
        return;
    }
    if property_count >= 3 && table.keys.len() * property_count >= 256 {
        // Wide dictionaries would repeat the same property comparisons for
        // each key. Index the program's small input layout during binding.
        let by_name: HashMap<_, _> = requested.collect();
        slots.extend(table.keys.iter().map(|key| by_name.get(key.as_ref()).copied().unwrap_or(UNUSED)));
    } else {
        slots.extend(table.keys.iter().map(|key| {
            requested.clone().find_map(|(name, slot)| (name == key.as_ref()).then_some(slot)).unwrap_or(UNUSED)
        }));
    }
}

// Keep the lookup inside encode's string arm. A nested closure here changes
// code generation for the per-feature loop, even for numeric inputs.
// Only bounded dictionaries have cache entries. An unknown string (-1) is a hit.
macro_rules! cached_code {
    ($codes:expr, $index:expr, |$text:ident| $lookup:expr) => {
        |$text| {
            let Some(code) = $codes.get_mut($index) else { return $lookup };
            if *code == UNSEEN {
                *code = $lookup as i16;
            }
            f64::from(*code)
        }
    };
}

impl TileBinding {
    #[inline]
    pub(super) fn enabled(&self, table: &TagTable, start: u32, end: u32) -> bool {
        #[cfg(any(test, feature = "internal-testing"))]
        if self.strategy == 0 {
            return false;
        }
        // A short tag stream owned entirely by one feature is cheaper to
        // scan directly. Keep binding wide records to avoid rescanning them
        // for every field. Each property takes two tag indices.
        table.keys.len() <= MAX_KEYS && (start != 0 || end as usize != table.tags.len() || table.tags.len() > 2 * CAP)
    }

    // Keep dictionary construction out of the per-feature loop. Programs that order a property
    // against strings are filled here on every call; `Some` carries their result.
    #[inline(never)]
    fn bind(
        &self,
        schema: &InputLayout,
        table: &Arc<TagTable>,
        tags: &[[u32; 2]],
        frame: &mut InputFrame,
        dict: &mut BoundDictionary,
    ) -> Option<Option<()>> {
        if schema.order_strings.is_empty() {
            self.build(schema, table, dict);
            return None;
        }
        if dict.ordered_table.as_ptr() != Arc::as_ptr(table) {
            self.build(schema, table, dict);
            dict.table = Weak::new();
            dict.ordered_table = Arc::downgrade(table);
        }
        Some(fill_ordered(schema, table, tags, dict, frame))
    }

    fn build(&self, schema: &InputLayout, table: &Arc<TagTable>, dict: &mut BoundDictionary) {
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.bytecode_binds += 1);
        dict.table = Arc::downgrade(table);
        property_slots(schema, table, &mut dict.slots);
        #[cfg(any(test, feature = "internal-testing"))]
        let cache_strings = self.strategy >= 2;
        #[cfg(not(any(test, feature = "internal-testing")))]
        let cache_strings = true;
        dict.string_ids.clear();
        if cache_strings
            && !schema.strings.is_empty()
            && schema.strings.len() <= i16::MAX as usize
            && table.values.len() <= MAX_VALUES
        {
            dict.string_ids.resize(table.values.len(), UNSEEN);
        }
        dict.order_slots.clear();
        dict.ranks.clear();
        // The verifier checks that ordering literals exist exactly when an order field does.
        if !schema.order_strings.is_empty() {
            order_slots(schema, table, &mut dict.order_slots);
            // The node limit keeps ranks far below this bound.
            if cache_strings && schema.order_strings.len() < i16::MAX as usize / 2 && table.values.len() <= MAX_VALUES {
                dict.ranks.resize(table.values.len(), UNSEEN);
            }
        }
    }

    #[inline]
    pub(super) fn fill(
        &self,
        schema: &InputLayout,
        table: &Arc<TagTable>,
        start: u32,
        end: u32,
        frame: &mut InputFrame,
        local: Option<&mut BoundDictionary>,
    ) -> Option<()> {
        let tags = table.pairs(start, end)?;
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.input_tags += tags.len());
        let mut guard;
        let dict = match local {
            Some(dict) => dict,
            None => {
                guard = crate::sync::try_lock(&self.current)?;
                &mut *guard
            }
        };
        // A weak reference keeps dictionary identities distinct across tile changes.
        if dict.table.as_ptr() != Arc::as_ptr(table)
            && let Some(result) = self.bind(schema, table, tags, frame, dict)
        {
            return result;
        }
        // Later valid tags overwrite earlier values for the same slot.
        const {
            assert!(CAP < UNUSED as usize);
        }
        for pair in tags {
            let Some(&slot) = dict.slots.get(pair[0] as usize) else { continue };
            if slot == UNUSED {
                continue;
            }
            let index = pair[1] as usize;
            let Some(value) = table.values.get(index) else { continue };
            frame[slot as usize] =
                encode(value.as_property_ref(), cached_code!(dict.string_ids, index, |text| schema.string_id(text)))?;
        }
        Some(())
    }
}

// Programs that order a property against strings have one entry per key in both maps.
fn fill_ordered(
    schema: &InputLayout,
    table: &TagTable,
    tags: &[[u32; 2]],
    dict: &mut BoundDictionary,
    frame: &mut InputFrame,
) -> Option<()> {
    for pair in tags {
        let key = pair[0] as usize;
        let Some(&slot) = dict.slots.get(key) else { continue };
        let order_slot = dict.order_slots[key];
        if slot == UNUSED && order_slot == UNUSED {
            continue;
        }
        let index = pair[1] as usize;
        let Some(value) = table.values.get(index) else { continue };
        if slot != UNUSED {
            frame[slot as usize] =
                encode(value.as_property_ref(), cached_code!(dict.string_ids, index, |text| schema.string_id(text)))?;
        }
        if order_slot != UNUSED {
            frame[order_slot as usize] =
                encode(value.as_property_ref(), cached_code!(dict.ranks, index, |text| schema.rank(text)))?;
        }
    }
    Some(())
}

// Memoize successful single-string evaluations by the ID visible to compiled code.
// Unlisted strings share an ID, but a tree fallback may still distinguish their original values.
type ResultCell = crate::sync::OnceLock<f64>;

pub(super) struct StringResultCache(Box<[ResultCell]>);

impl StringResultCache {
    pub(super) fn new(schema: &InputLayout) -> Self {
        #[cfg(any(test, feature = "internal-testing"))]
        let enabled = schema.binding.strategy >= 3;
        #[cfg(not(any(test, feature = "internal-testing")))]
        let enabled = true;
        let len = if enabled && schema.single_property() && (1..=super::MAX_STRING_IDS).contains(&schema.strings.len())
        {
            schema.strings.len() + 1
        } else {
            0
        };
        Self((0..len).map(|_| ResultCell::new()).collect())
    }

    #[inline]
    pub(super) fn cell(&self, frame: &InputFrame) -> Option<&ResultCell> {
        if self.0.is_empty() || frame[0][0] != super::STR {
            return None;
        }
        // Cache slot zero is reserved for strings with no literal ID.
        self.0.get((frame[0][1] + 1.) as usize)
    }

    // A previously interned string in the same tile can index a single-input
    // result directly, without materializing the VM frame.
    #[inline]
    pub(super) fn lookup(
        &self,
        binding: &TileBinding,
        local: Option<&BoundDictionary>,
        props: Option<&crate::Properties>,
    ) -> Option<f64> {
        if self.0.is_empty() {
            return None;
        }
        let crate::Properties::Tags(crate::TagRange { table, start, end }) = props? else { return None };
        let guard;
        let dict = match local {
            Some(dict) => dict,
            None => {
                guard = crate::sync::try_lock(&binding.current)?;
                &*guard
            }
        };
        if dict.table.as_ptr() != Arc::as_ptr(table) || dict.string_ids.is_empty() {
            return None;
        }
        let tags = table.pairs(*start, *end)?;
        // The last valid tag for the property wins. On any cache miss the
        // regular binding handles invalid value indices and non-string values.
        for pair in tags.iter().rev() {
            if dict.slots.get(pair[0] as usize) == Some(&0) {
                let Some(&id) = dict.string_ids.get(pair[1] as usize) else { continue };
                if id == UNSEEN {
                    return None;
                }
                return self.0.get((id + 1) as usize)?.get().copied();
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EvalContext, Expression, Feature, Properties, Value, compile_expression};
    use serde_json::{Value as Json, json};

    #[test]
    fn unknown_string_is_cached_but_uncached_ranks_are_not_truncated() {
        let mut ids = [UNSEEN];
        let mut lookup = cached_code!(ids, 0, |value| value);
        assert_eq!(lookup(-1.), -1.);
        assert_eq!(lookup(42.), -1.);
        let mut empty: [i16; 0] = [];
        let mut uncached = cached_code!(empty, 0, |value| value);
        assert_eq!(uncached(65536.), 65536.);
    }

    fn expression(source: Json) -> Expression {
        let expr = compile_expression(&source, &json!({"type":"number"}), None).unwrap();
        assert!(expr.compiled.is_some());
        expr
    }

    fn feature(table: &Arc<TagTable>, start: u32, end: u32) -> Feature {
        Feature {
            properties: Properties::tags(Arc::clone(table), start..end),
            geometry_type: Some(crate::GeometryType::LineString),
            ..Default::default()
        }
    }

    fn eval(expr: &Expression, feature: &Feature, zoom: f64) -> f64 {
        let ctx = EvalContext::at_zoom(zoom).with_feature(feature);
        let result = expr.compiled.as_ref().unwrap().eval(&ctx).unwrap().as_f64().unwrap();
        assert_eq!(result.to_bits(), expr.expr.evaluate(&ctx).unwrap().as_f64().unwrap().to_bits());
        result
    }

    fn label() -> Expression {
        expression(json!(["match", ["get", "class"], "tunnel", 1, "橋", 2, 3]))
    }

    #[test]
    fn dictionary_identity_and_unknown_ids() {
        let a = Arc::new(TagTable {
            keys: vec!["class".into(), "n".into()],
            values: vec![Value::from("橋"), Value::from("unknown")].into_iter().map(Into::into).collect(),
            tags: vec![0, 0, 0, 1],
            ..Default::default()
        });
        let b = Arc::new(TagTable {
            keys: vec!["n".into(), "class".into()],
            values: vec![Value::from("tunnel"), Value::from("other")].into_iter().map(Into::into).collect(),
            tags: vec![1, 0, 1, 1],
            ..Default::default()
        });
        let expr = label();
        let p = expr.compiled.as_ref().unwrap();
        for (table, value) in [(&a, 2.), (&b, 1.), (&a, 2.)] {
            assert_eq!(eval(&expr, &feature(table, 0, 2), 1.), value);
            assert_eq!(eval(&expr, &feature(table, 2, 4), 3.), 3.);
            assert_eq!(eval(&expr, &feature(table, 0, 0), 3.), 3.);
        }
        assert_eq!(p.function.results.0.iter().filter(|v| v.get().is_some()).count(), 3);
        // A scan must continue to use bytecode even if another worker owns
        // the one-off evaluator's binding. Inspect the local mapping as well
        // as the result so a silent fallback cannot make this test pass.
        let mut scan = expr.scan();
        {
            let _lock = crate::sync::try_lock(&p.inputs.binding.current).unwrap();
            for (table, value) in [(&a, 2.), (&b, 1.), (&a, 2.)] {
                let f = feature(table, 0, 2);
                let ctx = EvalContext::new(&f);
                assert_eq!(scan.evaluate(&ctx).as_f64(), Some(value));
                assert_eq!(scan.bindings.original.table.as_ptr(), Arc::as_ptr(table));
            }
        }
        let weak = Arc::downgrade(&a);
        drop(a);
        assert!(weak.upgrade().is_none());
        assert_eq!(eval(&expr, &feature(&b, 0, 2), 1.), 1.);
    }

    #[test]
    fn prepared_scan_binds_each_program_locally_even_on_the_same_tile() {
        let expr = expression(json!([
            "step",
            ["zoom"],
            ["match", ["get", "low"], "road", 1, 2],
            10,
            ["match", ["get", "high"], "rail", 3, 4]
        ]));
        let prepared = expr.prepare_zoom(14.);
        let property = crate::PropertyValue::from(expr.clone());
        let mut scan = expr.scan();
        let mut property_scan = property.scan();
        let original = expr.compiled.as_ref().unwrap();
        let specialized = prepared.program.as_ref().unwrap();
        let _original_lock = crate::sync::try_lock(&original.inputs.binding.current).unwrap();
        let _specialized_lock = crate::sync::try_lock(&specialized.inputs.binding.current).unwrap();
        let a = Arc::new(TagTable {
            keys: vec!["low".into(), "high".into()],
            values: vec![Value::from("road"), Value::from("rail")].into_iter().map(Into::into).collect(),
            tags: vec![0, 0, 1, 1, 0, 1, 1, 0],
            ..Default::default()
        });
        let b = Arc::new(TagTable {
            keys: vec!["high".into(), "low".into()],
            values: vec![Value::from("rail"), Value::from("road")].into_iter().map(Into::into).collect(),
            tags: vec![0, 0, 1, 1, 0, 1, 1, 0],
            ..Default::default()
        });
        for table in [&a, &b, &a] {
            for (start, low, high) in [(0, 1., 3.), (4, 2., 4.)] {
                let f = feature(table, start, start + 4);
                let mut ctx = EvalContext::new(&f);
                for (zoom, expected) in [(14., high), (8., low), (14., high)] {
                    ctx.environment.globals.zoom = zoom;
                    crate::compiler::counts();
                    assert_eq!(scan.evaluate(&ctx).as_f64(), Some(expected));
                    assert_eq!(crate::compiler::counts()[2..], [1, 1, 0]);
                    // A tree fallback would return the same value while both locks are held.
                    assert_eq!(property_scan.evaluate(&ctx).as_f64(), Some(expected));
                    assert_eq!(crate::compiler::counts()[2..], [1, 1, 0]);
                }
            }
            assert_eq!(scan.bindings.specialized.table.as_ptr(), Arc::as_ptr(table));
        }
    }

    #[test]
    fn duplicate_keys_reordered_tags_missing_null_and_type_mismatches() {
        let t = Arc::new(TagTable {
            keys: vec!["class".into(), "n".into(), "class".into()],
            values: vec![Value::from("tunnel"), Value::from("橋"), Value::Number(2.), Value::Null, Value::Bool(true)]
                .into_iter()
                .map(Into::into)
                .collect(),
            tags: vec![0, 0, 1, 2, 2, 1, 0, 99, 99, 1, 2, 3, 2, 4, 1, 4],
            ..Default::default()
        });
        let e = label();
        assert_eq!(eval(&e, &feature(&t, 0, 10), 1.), 2.);
        assert_eq!(eval(&e, &feature(&t, 0, 12), 1.), 3.);
        assert_eq!(eval(&e, &feature(&t, 12, 16), 1.), 3.);
        let presence = expression(json!(["case", ["has", "class"], 4, 0]));
        assert_eq!(eval(&presence, &feature(&t, 10, 12), 0.), 4.);
        assert_eq!(eval(&presence, &feature(&t, 6, 10), 0.), 0.);
        let e =
            expression(json!(["case", ["==", ["get", "class"], "橋"], ["+", ["number", ["get", "n"]], ["zoom"]], 0]));
        let f = feature(&t, 0, 10);
        assert_eq!(eval(&e, &f, 1.25), 3.25);
        assert_eq!(eval(&e, &f, 2.75), 4.75);
        let f = feature(&t, 0, 16);
        assert_eq!(eval(&e, &f, 1.), 0.);
        let e = expression(json!(["number", ["get", "n"]]));
        let ctx = EvalContext::new(&f);
        assert!(e.compiled.as_ref().unwrap().eval(&ctx).is_none());
    }

    #[test]
    fn results_are_local_to_the_program_and_only_depend_on_one_string() {
        let t = Arc::new(TagTable {
            keys: vec!["class".into(), "n".into()],
            values: vec![Value::from("橋"), Value::Number(1.), Value::Number(3.)].into_iter().map(Into::into).collect(),
            tags: vec![0, 0, 1, 1, 0, 0, 1, 2],
            ..Default::default()
        });
        let a = feature(&t, 0, 4);
        let b = feature(&t, 4, 8);
        let x = label();
        let y = expression(json!(["match", ["get", "class"], "橋", 77, 3]));
        for _ in 0..2 {
            assert_eq!(eval(&x, &a, 1.), 2.);
            assert_eq!(eval(&y, &a, 1.), 77.);
        }
        for (op, expected) in [(json!(["zoom"]), [1., 2.]), (json!(["number", ["get", "n"]]), [1., 3.])] {
            let e = expression(json!(["case", ["==", ["get", "class"], "橋"], op, 0]));
            assert_eq!(eval(&e, &a, 1.), expected[0]);
            assert_eq!(eval(&e, &b, 2.), expected[1]);
            assert!(e.compiled.as_ref().unwrap().function.results.0.is_empty());
        }
        // If a guard fails, do not populate the cache entry for unknown strings.
        let e = expression(json!(["match", ["get", "class"], "other", 9, ["number", ["get", "class"]]]));
        let program = e.compiled.as_ref().unwrap();
        let ctx = EvalContext::new(&a);
        assert!(program.eval(&ctx).is_none());
        assert!(program.function.results.0[0].get().is_none());
    }

    #[test]
    fn cached_string_comparisons_use_the_last_valid_tag_and_bound_state() {
        let table = Arc::new(TagTable {
            keys: vec!["class".into(), "class".into()],
            values: vec![Value::from("road"), Value::from("other"), Value::Null].into_iter().map(Into::into).collect(),
            tags: vec![0, 0, 1, 1, 0, 99, 0, 0, 1, 2],
            ..Default::default()
        });
        let filter = json!(["==", ["get", "class"], ["global-state", "target"]]);
        for target in ["road", "other"] {
            let e = crate::compile_filter(
                &filter,
                Some(&crate::GlobalState::from_values(&json!({"target":target})).unwrap()),
            )
            .unwrap();
            let p = e.compiled.as_ref().unwrap();
            for (end, class) in [(2, "road"), (4, "other"), (6, "other"), (8, "road"), (10, "")] {
                let f = feature(&table, 0, end);
                let ctx = EvalContext::new(&f);
                let expected = target == class;
                assert!(matches!(p.eval(&ctx), Some(Value::Bool(b)) if b == expected));
                let hit = p.function.results.lookup(&p.inputs.binding, None, Some(&f.properties));
                if end == 10 {
                    assert!(hit.is_none());
                } else {
                    assert_eq!(hit, Some(f64::from(expected)));
                }
            }
        }
    }

    #[test]
    fn changing_inputs_across_shared_and_single_feature_tables() {
        let shared = Arc::new(TagTable {
            keys: vec!["n".into(), "extra".into()],
            values: vec![Value::Number(2.), Value::Number(4.)].into_iter().map(Into::into).collect(),
            tags: vec![0, 0, 1, 1, 1, 0, 0, 1],
            ..Default::default()
        });
        let single = Arc::new(TagTable {
            keys: vec!["extra".into(), "n".into()],
            values: vec![Value::Number(8.), Value::Number(9.)].into_iter().map(Into::into).collect(),
            tags: vec![1, 0, 1, 1, 1, 99, 88, 1],
            ..Default::default()
        });
        let e = expression(json!([
            "+",
            ["zoom"],
            ["number", ["get", "n"], 0],
            ["match", ["geometry-type"], "LineString", 10, "Point", 20, 0]
        ]));
        let binding = &e.compiled.as_ref().unwrap().inputs.binding;
        assert_eq!(eval(&e, &feature(&shared, 0, 4), 1.), 13.);
        assert_eq!(eval(&e, &feature(&single, 0, 8), 2.), 21.);
        assert_eq!(crate::sync::try_lock(&binding.current).unwrap().table.as_ptr(), Arc::as_ptr(&shared));
        let mut point = feature(&shared, 4, 8);
        point.geometry_type = Some(crate::GeometryType::Point);
        assert_eq!(eval(&e, &point, 3.), 27.);
        assert_eq!(eval(&e, &feature(&shared, 2, 4), 4.), 14.);
    }

    #[test]
    fn large_dictionaries_keep_regular_lookup_semantics() {
        let expr = label();
        for (keys, values) in [(MAX_KEYS + 1, 1), (1, MAX_VALUES + 1)] {
            let table = Arc::new(TagTable {
                keys: vec!["class".into(); keys],
                values: vec![Value::from("橋"); values].into_iter().map(Into::into).collect(),
                tags: vec![keys as u32 - 1, values as u32 - 1, 0, 0],
                ..Default::default()
            });
            assert_eq!(eval(&expr, &feature(&table, 0, 2), 1.), 2.);
            let p = expr.compiled.as_ref().unwrap();
            assert!(crate::sync::try_lock(&p.inputs.binding.current).unwrap().string_ids.is_empty());
        }
    }

    #[test]
    fn slot_lookup_matches_duplicate_keys_and_skips_non_property_inputs() {
        let mut layout = InputLayout::default();
        layout.field(InputField::Property("width".into())).unwrap();
        layout.field(InputField::Zoom).unwrap();
        layout.field(InputField::Property("label".into())).unwrap();
        layout.field(InputField::Property("visible".into())).unwrap();
        for count in [4, 180] {
            let keys = ["width", "label", "visible", "width", "other", "zoom"]
                .into_iter()
                .cycle()
                .take(count)
                .map(Arc::from)
                .collect();
            let table = TagTable { keys, ..Default::default() };
            let mut slots = Vec::new();
            property_slots(&layout, &table, &mut slots);
            let expected = [0, 2, 3, 0, UNUSED, UNUSED].into_iter().cycle().take(count).collect::<Vec<_>>();
            assert_eq!(slots, expected);
            property_slots(&layout, &table.with_key_index(), &mut slots);
            assert_eq!(slots, expected);
        }
    }
}
