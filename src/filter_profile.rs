//! Diagnostic counters for the isolated Matcher benchmark.
use std::cell::RefCell;

#[derive(Debug, Default)]
pub struct Profile {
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
