#[path = "support/timing.rs"]
mod timing;
use timing::{now, report};
fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    measure(std::env::args().skip(1).filter(|s| s != "--bench").map(|p| std::fs::read(p).unwrap()));
}
#[cfg(target_arch = "wasm32")]
#[unsafe(no_mangle)]
pub extern "C" fn run(count: usize) {
    #[link(wasm_import_module = "bench")]
    unsafe extern "C" {
        safe fn size(i: usize) -> usize;
        safe fn load(i: usize, p: *mut u8);
    }
    measure((0..count).map(|i| {
        let mut d = vec![0; size(i)];
        load(i, d.as_mut_ptr());
        d
    }))
}
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
struct Meter;
static LIVE: AtomicUsize = AtomicUsize::new(0);
#[global_allocator]
static ALLOC: Meter = Meter;
unsafe impl GlobalAlloc for Meter {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(l) };
        if !p.is_null() {
            LIVE.fetch_add(l.size(), Relaxed);
        }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size(), Relaxed);
        unsafe { System.dealloc(p, l) }
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, l, n) };
        if !q.is_null() {
            LIVE.fetch_add(n.wrapping_sub(l.size()), Relaxed);
        }
        q
    }
}
fn measure(files: impl Iterator<Item = Vec<u8>>) {
    for f in files {
        let mut times = Vec::with_capacity(25);
        for i in 0..30 {
            let start = now();
            let mem = LIVE.load(Relaxed);
            let doc: serde_json::Value = serde_json::from_slice(&f).unwrap();
            let (s, e) = ml_style_vm::style::Style::parse_lenient_with_editor(doc);
            let mut e = e.unwrap();
            let init = now() - start;
            let retained = LIVE.load(Relaxed) - mem;
            let id = e.layers()[0].id().to_string();
            let start = now();
            e.set_zoom_range(&id, Some(1.), Some(23.)).unwrap();
            let edit = now() - start;
            std::hint::black_box((&s, &e));
            if i >= 5 {
                times.push([init, edit, retained as f64, (LIVE.load(Relaxed) - mem) as f64]);
            }
        }
        for j in 0..4 {
            times.sort_by(|a, b| a[j].total_cmp(&b[j]));
            report(&format!("{} {j} {:.4}", f.len(), times[12][j]));
        }
    }
}
