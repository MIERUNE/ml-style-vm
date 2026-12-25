//! Per-thread diagnostics for the filter and tile benchmarks.
use std::cell::RefCell;

pub use crate::compiler::diagnostics::{Fallback, Inspection, inspect};

#[derive(Debug, Default)]
pub struct Profile {
    pub matcher_inputs: usize,
    pub matcher_plans: usize,
    pub constraint_analyses: usize,
    pub classified_rows: usize,
    /// Calls to Feature::new during the measured phase, including any made by the caller.
    pub owned_features: usize,
    pub grouped_hits: usize,
    pub tile_hits: usize,
    pub grouped_misses: usize,
    pub bytecode_binds: usize,
    pub property_binds: usize,
    pub property_rows: usize,
    pub property_hits: usize,
    /// Property scans constructed via `PropertyPlan::scan` or internal plan scans.
    pub property_scans: usize,
    /// Property scans whose plan reads no feature or sample inputs.
    pub property_fixed_scans: usize,
    /// Expressions prepared for a zoom during property scan construction.
    pub property_zoom_prepares: usize,
    /// Runtime evaluations executed by the tree interpreter.
    pub tree_evals: usize,
    /// `PropertyPlan` instances with row-cache reuse enabled.
    pub row_cache_enabled: usize,
    /// Reasons why `PropertyPlan::new` left row-cache reuse disabled.
    pub row_cache_disabled: std::collections::BTreeMap<&'static str, usize>,
    /// Output memoization modes recorded by `PropertyPlan::build`.
    pub property_memo: std::collections::BTreeMap<&'static str, usize>,
    pub before_dispatch: usize,
    pub candidates: usize,
    pub fused: usize,
    pub batches: usize,
    pub vm_calls: usize,
    /// VM evaluations that failed a bytecode guard, including checked loads.
    pub vm_bails: usize,
    pub nonfinite_results: usize,
    /// Probes and evaluations skipped by the single-string result cache.
    pub string_lookups: usize,
    pub string_hits: usize,
    /// Probes and evaluations skipped by the bound property dictionary.
    pub tag_lookups: usize,
    pub tag_hits: usize,
    /// Attempts to evaluate a zoom-specialized scalar program.
    pub specialized_scalar: usize,
    pub label_calls: usize,
    pub instructions: usize,
    pub opcodes: std::collections::BTreeMap<&'static str, usize>,
    pub branches: usize,
    pub input_tags: usize,
    pub string_ids: usize,
}

thread_local! {
    static PROFILE: RefCell<Profile> = RefCell::default();
}

pub(crate) fn update(f: impl FnOnce(&mut Profile)) {
    PROFILE.with_borrow_mut(f);
}

pub fn take() -> Profile {
    let mut p = PROFILE.take();
    // Some guards exit directly without executing the Bail instruction.
    // Every successful invocation executes exactly one of these returns.
    let returns = |name| p.opcodes.get(name).copied().unwrap_or(0);
    p.vm_bails = p.vm_calls - returns("Return") - returns("ReturnMask");
    p
}
