//! Per-thread diagnostics for the filter and tile benchmarks.
use std::cell::RefCell;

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
    pub before_dispatch: usize,
    pub candidates: usize,
    pub fused: usize,
    pub batches: usize,
    pub vm_calls: usize,
    pub instructions: usize,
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
    PROFILE.take()
}
