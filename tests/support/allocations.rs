use std::{
    alloc::{GlobalAlloc, Layout, System},
    cell::Cell,
};

thread_local! {
    // Allocator callbacks must not allocate or unwind, including during thread teardown.
    static COUNTS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
}

struct Counter;
#[global_allocator]
static ALLOCATOR: Counter = Counter;

fn record(bytes: usize) {
    let _ = COUNTS.try_with(|counts| {
        if let Some((n, total)) = counts.get() {
            counts.set(Some((n.saturating_add(1), total.saturating_add(bytes))));
        }
    });
}

// SAFETY: every request is forwarded unchanged to System, including the original
// layout for deallocation and reallocation. The counter never accesses the pointers.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size());
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        record(size);
        unsafe { System.realloc(ptr, layout, size) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Sample the active request counter without ending the measurement.
#[cfg(target_arch = "wasm32")]
pub fn snapshot() -> (usize, usize) {
    COUNTS.get().unwrap_or_default()
}

pub fn measure(name: &str, mut f: impl FnMut()) -> (usize, usize) {
    f();
    COUNTS.set(Some((0, 0)));
    f();
    let counts = COUNTS.replace(None).unwrap();
    eprintln!("{name}: {} allocations, {} bytes requested", counts.0, counts.1);
    counts
}
