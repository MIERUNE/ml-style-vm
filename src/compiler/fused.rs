//! Compile related style expressions together. Functions of
//! a single string can also reuse their outputs across features and tiles.
use super::{Arena, Bin, Boolean, CAP, Function, InputLayout, NodeId, Op, Type, count, mode};
#[cfg(any(test, feature = "internal-testing"))]
use crate::GeometryType;
use crate::{Expression, Properties};
use alloc::vec::Vec;

use super::tile_inputs::BoundDictionary;
mod plan;
pub(crate) use plan::FilterWorker;
pub use plan::{FilterPlan, FilterScan, FilterStats};

/// Enable fused filter evaluation in tests.
pub const FILTERS: u8 = 2;

#[cfg(any(test, feature = "internal-testing"))]
thread_local! {
    /// Thread-local mask of enabled filter optimizations.
    pub static FUSION: core::cell::Cell<u8> = const { core::cell::Cell::new(FILTERS) };
}

pub(super) fn enabled() -> u8 {
    if mode() == 0 {
        return 0;
    }
    #[cfg(any(test, feature = "internal-testing"))]
    return FUSION.get();
    #[cfg(not(any(test, feature = "internal-testing")))]
    {
        FILTERS
    }
}

// Reserve the highest bit to signal a fallback for the feature without overloading any filter result.
const FALLBACK: u32 = 1 << 31;
pub(super) const MAX_FILTERS: usize = 31;

/// Position of a filter within a particular batch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FilterSlot(u32);

#[cfg(any(test, feature = "internal-testing"))]
impl FilterSlot {
    /// Zero-based position within the batch, as returned by [`FilterResult::matching_indices`].
    pub const fn index(self) -> usize {
        self.0.trailing_zeros() as usize
    }
}

/// Active filters from the same batch.
#[derive(Default)]
#[cfg(any(kani, test, feature = "internal-testing"))]
pub struct FilterSet(u32);
#[cfg(any(test, feature = "internal-testing"))]
impl FilterSet {
    /// Mark the filter slot as matched.
    pub fn insert(&mut self, slot: FilterSlot) {
        self.0 |= slot.0;
    }
}

/// Decisions for one feature. A failed guard requires individual evaluation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FilterResult(u32);
#[cfg(any(kani, test, feature = "internal-testing"))]
impl FilterResult {
    /// Query a slot from the batch that produced this result. `None` means the
    /// original expression must be evaluated before accepting or rejecting the feature.
    pub fn get(self, slot: FilterSlot) -> Option<bool> {
        (self.0 & FALLBACK == 0).then_some(self.0 & slot.0 != 0)
    }
    /// Matching filter indices in ascending order, relative to this batch.
    /// Add the range start from [`FilterBatch::compile`] for input indices.
    /// An empty iterator means no matches. `None` requires individual evaluation.
    pub fn matching_indices(self) -> Option<impl Iterator<Item = usize>> {
        if self.0 & FALLBACK != 0 {
            return None;
        }
        let mut bits = self.0;
        Some(core::iter::from_fn(move || {
            if bits == 0 {
                return None;
            }
            let index = bits.trailing_zeros() as usize;
            bits &= bits - 1;
            Some(index)
        }))
    }

    /// Includes unknown results so that early rejection is conservative.
    pub fn may_match(self, active: &FilterSet) -> bool {
        self.0 & (active.0 | FALLBACK) != 0
    }
}

#[cfg(kani)]
#[kani::proof]
#[kani::unwind(32)]
fn filter_mask_sound() {
    let bits: u32 = kani::any();
    let active = FilterSet(kani::any());
    kani::assume(bits < 1 << MAX_FILTERS && active.0 < 1 << MAX_FILTERS);
    let result = FilterResult(bits);
    // The producer currently clears the low bits. They must never override fallback.
    let fallback = FilterResult(FALLBACK | bits);
    assert!(fallback.may_match(&active));
    assert!(fallback.matching_indices().is_none());
    assert_eq!(result.may_match(&active), bits & active.0 != 0);
    let mut indices = result.matching_indices().unwrap();
    for i in 0..MAX_FILTERS {
        let slot = FilterSlot(1 << i);
        let matched = (bits >> i) & 1 == 1;
        assert_eq!(fallback.get(slot), None);
        assert_eq!(result.get(slot), Some(matched));
        if matched {
            assert_eq!(indices.next(), Some(i));
        }
    }
    assert_eq!(indices.next(), None);
}

// Cheap non-recursive tag for filtering out obvious mismatches before `same`.
#[inline]
fn node_tag(nodes: &[Op], id: NodeId) -> u8 {
    match &nodes[id] {
        Op::Const(_) => 0,
        Op::Load(i, j) => 1 + ((((*i as u8) << 1) | (*j as u8)) & 31),
        Op::Truthy { slot, .. } => 33 + (*slot as u8 & 15),
        Op::Binary(_, _, _) => 49,
        Op::Unary(_, _) => 50,
        Op::If(_, _, _) => 51,
        Op::Guard(_, _) => 52,
        Op::Lookup(_, _) => 53,
        Op::Lerp { .. } => 54,
        Op::Bind { .. } => 55,
        Op::Local => 56,
    }
}

// Share tests only after their common path has been selected. A guard in an unused branch cannot invalidate the result.
fn factor(arena: &Arena, mut terms: Vec<(NodeId, u32)>) -> NodeId {
    // Keep the unfactored IR as a benchmark control.
    #[cfg(any(test, feature = "internal-testing"))]
    if !super::VM_ENABLED.get() {
        return terms.into_iter().fold(arena.lit(0.), |mask, (test, bit)| {
            arena.bin(Bin::Add, mask, arena.branch(test, arena.lit(bit as f64), arena.lit(0.)))
        });
    }
    let mut mask = None;
    let mut accepted = 0;
    while let Some((expr, bit)) = terms.pop() {
        enum Action {
            Const(f64),
            Split(NodeId, Vec<(NodeId, u32)>, Vec<(NodeId, u32)>),
            SingleConditional,
            Combined(u32),
        }
        let action = {
            let nodes = arena.nodes();
            if let Op::Const(n) = nodes[expr] {
                Action::Const(n)
            } else if let Op::If(test, a, b) = nodes[expr] {
                let test_tag = node_tag(&nodes, test);
                let mut yes = vec![(a, bit)];
                let mut no = vec![(b, bit)];
                terms.retain(|(other, other_bit)| {
                    if let Op::If(c, x, y) = nodes[*other]
                        && node_tag(&nodes, c) == test_tag
                        && super::same(&nodes, &nodes[test], &nodes[c])
                    {
                        yes.push((x, *other_bit));
                        no.push((y, *other_bit));
                        return false;
                    }
                    true
                });
                if yes.len() > 1 { Action::Split(test, yes, no) } else { Action::SingleConditional }
            } else {
                let expr_tag = node_tag(&nodes, expr);
                let mut bits = bit;
                terms.retain(|(other, other_bit)| {
                    if node_tag(&nodes, *other) == expr_tag && super::same(&nodes, &nodes[expr], &nodes[*other]) {
                        bits |= other_bit;
                        return false;
                    }
                    true
                });
                Action::Combined(bits)
            }
        };
        let part = match action {
            Action::Const(n) => {
                if n != 0. {
                    accepted |= bit;
                }
                continue;
            }
            Action::Split(test, yes, no) => arena.branch(test, factor(arena, yes), factor(arena, no)),
            Action::SingleConditional => arena.branch(expr, arena.lit(bit as f64), arena.lit(0.)),
            Action::Combined(bits) => arena.branch(expr, arena.lit(bits as f64), arena.lit(0.)),
        };
        mask = Some(match mask {
            None => part,
            Some(prev) => arena.bin(Bin::Add, prev, part),
        });
    }
    match mask {
        None => arena.lit(accepted as f64),
        Some(op) if accepted == 0 => op,
        Some(op) => arena.bin(Bin::Add, op, arena.lit(accepted as f64)),
    }
}

/// A compiled group of predicates sharing their feature inputs. A runtime error
/// that decides a predicate rejects the feature, as `Expression::evaluate` does.
pub struct FilterBatch {
    len: usize,
    inputs: InputLayout,
    pub(super) function: Function<true>,
    // Whether the mask is one test whose false branch is the constant 0.
    #[cfg(feature = "internal-testing")]
    single_outer_test: bool,
}
impl core::fmt::Debug for FilterBatch {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("FilterBatch").field(&self.inputs.fields).finish()
    }
}
impl FilterBatch {
    /// Whether this predicate can use a batch that rejects on evaluation errors.
    /// A true default requires individual evaluation even for supported bytecode.
    pub fn supports(e: &Expression) -> bool {
        enabled() & FILTERS != 0
            && !e.default.is_truthy()
            && e.compiled.as_ref().is_some_and(|p| p.kind == Boolean && p.inputs.supports_batch())
    }

    /// Return disjoint ranges into the input slice. Evaluate uncovered filters individually.
    #[cfg(any(test, feature = "internal-testing"))]
    pub fn compile(filters: &[&Expression]) -> Vec<(core::ops::Range<usize>, Self)> {
        Self::compile_batches(filters, None)
    }

    fn compile_batches(filters: &[&Expression], zoom: Option<f64>) -> Vec<(core::ops::Range<usize>, Self)> {
        fn split(
            filters: &[&Expression],
            start: usize,
            zoom: Option<f64>,
            out: &mut Vec<(core::ops::Range<usize>, FilterBatch)>,
        ) {
            let min_split = if zoom.is_some() { 1 } else { 2 };
            if let Some(batch) = FilterBatch::build(filters, zoom) {
                out.push((start..start + filters.len(), batch));
            } else if filters.len() > min_split {
                // A shared frame or program can exceed the budget even if each predicate fits.
                let (left, right) = filters.split_at(filters.len() / 2);
                split(left, start, zoom, out);
                split(right, start + left.len(), zoom, out);
            }
        }

        let eligible = if zoom.is_some() { Self::can_specialize } else { Self::supports };
        let min_split = if zoom.is_some() { 1 } else { 2 };
        let mut out = Vec::new();
        let mut pos = 0;
        while pos < filters.len() {
            if !eligible(filters[pos]) {
                pos += 1;
                continue;
            }
            let end = (pos + MAX_FILTERS).min(filters.len());
            let (arena, inputs, terms, rebuild_prefix) = Self::lower_prefix(&filters[pos..end], zoom, eligible);
            let count = terms.len();
            if count == 0
                || (count == 1 && (zoom.is_none() || !filters[pos].dependencies().contains(crate::Dependencies::ZOOM)))
            {
                pos += 1;
                continue;
            }
            if rebuild_prefix {
                split(&filters[pos..pos + count], pos, zoom, &mut out);
            } else if let Some(batch) = Self::finish(arena, inputs, terms) {
                out.push((pos..pos + count, batch));
            } else if count > min_split {
                let slice = &filters[pos..pos + count];
                let (left, right) = slice.split_at(slice.len() / 2);
                split(left, pos, zoom, &mut out);
                split(right, pos + left.len(), zoom, &mut out);
            }
            pos += count;
        }
        out
    }

    /// Slots in input order for this batch only.
    pub fn slots(&self) -> impl Iterator<Item = FilterSlot> {
        (0..self.len).map(|i| FilterSlot(1 << i))
    }

    fn can_specialize(f: &Expression) -> bool {
        // Discarding inactive zoom arms can make an unsupported filter compilable.
        f.expr.ty == Type::Boolean
            && !f.default.is_truthy()
            && (Self::supports(f) || f.dependencies().contains(crate::Dependencies::ZOOM))
    }

    fn lower_prefix(
        filters: &[&Expression],
        zoom: Option<f64>,
        eligible: fn(&Expression) -> bool,
    ) -> (Arena, InputLayout, Vec<(NodeId, u32)>, bool) {
        let arena = Arena::default();
        let mut inputs = InputLayout::default();
        // The operands use distinct bits, so addition combines them exactly.
        // Bound unfactored IR growth while allowing shared outer conditions to
        // collapse in `factor()`. `Function::build` enforces `MAX_OPS` afterward.
        let mut budget = super::MAX_OPS * 8;
        let mut terms = Vec::with_capacity(filters.len());
        let mut rebuild_prefix = false;
        for (i, &e) in filters.iter().enumerate() {
            if !eligible(e) {
                break;
            }
            let checkpoint = inputs.checkpoint(&arena);
            // Keep the per-filter AST node limit independent of batch size so
            // larger batches are bounded by `budget`, `CAP`, and `order_strings`.
            inputs.nodes = 0;
            // An evaluation error rejects the feature in this layer only.
            let lowered = super::Lowering {
                arena: &arena,
                inputs: &mut inputs,
                state: e.global_state.as_ref(),
                on_error: Some(false),
                filter_zoom: zoom,
                zoom: None,
                conditional: false,
            }
            .lower(&e.expr, Boolean)
            .filter(|&test| inputs.supports_batch() && arena.budget(test, &mut budget).is_some());

            if let Some(test) = lowered {
                terms.push((test, 1u32 << i));
            } else {
                rebuild_prefix = !inputs.try_rollback(&arena, checkpoint);
                break;
            }
        }
        (arena, inputs, terms, rebuild_prefix)
    }

    fn finish(arena: Arena, inputs: InputLayout, terms: Vec<(NodeId, u32)>) -> Option<Self> {
        let len = terms.len();
        let mask = factor(&arena, terms);
        #[cfg(feature = "internal-testing")]
        let single_outer_test =
            matches!(arena.nodes()[mask], Op::If(_, _, no) if matches!(arena.nodes()[no], Op::Const(0.)));
        let function = Function::build(arena, mask, &inputs, len)?;
        Some(Self {
            inputs,
            function,
            len,
            #[cfg(feature = "internal-testing")]
            single_outer_test,
        })
    }

    fn build(filters: &[&Expression], zoom: Option<f64>) -> Option<Self> {
        let eligible = if zoom.is_some() { Self::can_specialize } else { Self::supports };
        if filters.is_empty() || filters.len() > MAX_FILTERS {
            return None;
        }
        // Even one predicate can benefit from eliminating zoom branches.
        if let [only] = filters
            && (zoom.is_none() || !only.dependencies().contains(crate::Dependencies::ZOOM))
        {
            return None;
        }
        let (arena, inputs, terms, _) = Self::lower_prefix(filters, zoom, eligible);
        if terms.len() != filters.len() {
            return None;
        }
        Self::finish(arena, inputs, terms)
    }

    /// Evaluate all predicates on one feature, using the zoom for filter evaluation.
    #[cfg(any(test, feature = "internal-testing"))]
    pub fn evaluate(&self, zoom: f64, geometry: GeometryType, props: &Properties) -> FilterResult {
        self.run(zoom, Some(geometry.as_str()), props, None)
    }

    fn run(
        &self,
        zoom: f64,
        geometry: Option<&str>,
        props: &Properties,
        local: Option<&mut BoundDictionary>,
    ) -> FilterResult {
        count(2);
        let mut frame = [[0.; 2]; CAP];
        if self.inputs.fill(local, zoom, geometry, Some(props), &mut frame).is_some()
            && let Some(mask) = self.function.eval(&frame)
        {
            count(3);
            return FilterResult(mask as u32);
        }
        count(4);
        FilterResult(FALLBACK)
    }
}

/// Inspection for tests, with the `internal-testing` feature.
#[cfg(feature = "internal-testing")]
#[doc(hidden)]
impl FilterBatch {
    pub fn field_count(&self) -> usize {
        self.inputs.fields.len()
    }
    /// This shape branches once and contributes no bits on the false path.
    pub fn single_outer_test(&self) -> bool {
        self.single_outer_test
    }
    pub fn has_bytecode(&self) -> bool {
        matches!(self.function.code, super::Code::Bytecode(_))
    }
}

#[cfg(test)]
mod tests {
    use crate::compiler::{Op, same};

    #[test]
    fn matching_indices_preserve_slot_order_and_bailouts() {
        use super::{FALLBACK, FilterResult, FilterSlot, MAX_FILTERS};
        for index in 0..MAX_FILTERS {
            assert_eq!(FilterSlot(1 << index).index(), index);
        }
        for bits in [0, 1, 1 << 30, FALLBACK - 1] {
            let fallback = FilterResult(FALLBACK | bits);
            assert!(fallback.matching_indices().is_none());
            assert_eq!(fallback.get(FilterSlot(1)), None);
            assert!(fallback.may_match(&super::FilterSet::default()));
        }
        assert_eq!(FilterResult(0).matching_indices().unwrap().next(), None);
        assert!(FilterResult(1 << 30 | 5).matching_indices().unwrap().eq([0, 2, 30]));
    }

    #[test]
    fn signed_zero_constants_differ() {
        assert!(!same(&[], &Op::Const(0.), &Op::Const(-0.)));
    }

    #[test]
    fn zoom_specialized_pair_splits_into_singletons_when_combined_ops_overflow() {
        use super::FilterBatch;
        use crate::{EvalContext, Feature, GeometryType, Properties, Value, compile_filter};
        use serde_json::{Value as Json, json};

        let big_zoom_filter = |key: &str| {
            let mut any = vec![json!("any")];
            for i in 0..30 {
                any.push(json!(["<", ["number", ["get", key], ["get", "k2"], ["get", "k3"], 0], i]));
            }
            compile_filter(&json!(["all", [">=", ["zoom"], 8], Json::Array(any)]), None).unwrap()
        };

        let f0 = big_zoom_filter("a");
        let f1 = big_zoom_filter("b");
        assert!(FilterBatch::build(&[&f0], Some(10.0)).is_some(), "f0 must fit individually");
        assert!(FilterBatch::build(&[&f1], Some(10.0)).is_some(), "f1 must fit individually");
        assert!(
            FilterBatch::build(&[&f0, &f1], Some(10.0)).is_none(),
            "combined pair must exceed MAX_OPS to exercise the count == 2 split"
        );

        let batches = FilterBatch::compile_batches(&[&f0, &f1], Some(10.0));
        assert_eq!(batches.len(), 2);
        assert_eq!(batches[0].0, 0..1);
        assert_eq!(batches[1].0, 1..2);

        for (a, b) in [(0.0, 0.0), (50.0, 100.0), (500.0, -5.0)] {
            let Value::Object(obj) = Value::from_json(&json!({"a": a, "b": b})) else { unreachable!() };
            let props = Properties::Object(obj);
            let feature = Feature::new(props.clone()).with_geometry_type(GeometryType::Point);
            let ctx = EvalContext::at_zoom(10.0).with_feature(&feature);
            for (idx, expr) in [&f0, &f1].into_iter().enumerate() {
                let got = batches[idx].1.evaluate(10.0, GeometryType::Point, &props);
                let matched = got.matching_indices().unwrap().next().is_some();
                assert_eq!(matched, expr.evaluate(&ctx).is_truthy(), "idx={idx} a={a} b={b}");
            }
        }
    }
}
