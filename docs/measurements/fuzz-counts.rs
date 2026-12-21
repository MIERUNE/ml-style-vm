// Append to a temporary harness with its entry point renamed to run (see fuzz-seeds.md).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LLVMFuzzerTestOneInput(data: *const u8, size: usize) -> i32 {
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    static ACCEPTED: AtomicUsize = AtomicUsize::new(0);
    static LOWERED: AtomicUsize = AtomicUsize::new(0);
    static FAST: AtomicUsize = AtomicUsize::new(0);
    static DISPATCHES: AtomicUsize = AtomicUsize::new(0);

    let rc = unsafe { run(data, size) };
    let n = CALLS.fetch_add(1, Relaxed) + 1;
    let a = ACCEPTED.fetch_add((rc == 0) as usize, Relaxed) + (rc == 0) as usize;
    let [_, lowered, _, fast, _] = ml_style_vm::internal_testing::counts();
    let l = LOWERED.fetch_add((lowered > 0) as usize, Relaxed) + (lowered > 0) as usize;
    let f = FAST.fetch_add((fast > 0) as usize, Relaxed) + (fast > 0) as usize;
    let d = DISPATCHES.fetch_add(fast, Relaxed) + fast;
    // Sample process CPU time without stopping the campaign or changing libFuzzer's schedule.
    #[cfg(target_os = "macos")]
    if n % 32 == 0 {
        static REPORTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        unsafe extern "C" {
            fn clock() -> std::ffi::c_ulong;
        }
        let micros = unsafe { clock() };
        if micros >= 2_000_000 && !REPORTED.swap(true, Relaxed) {
            eprintln!("cpu_us {micros} accepted {a}/{n} lowered {l} fast {f} dispatches {d}");
        }
    }
    if matches!(n, 1012 | 2000 | 3000 | 5000 | 10000 | 20000 | 50000 | 100000 | 200000) {
        eprintln!("accepted {a}/{n} lowered {l} fast {f} dispatches {d}");
    }
    rc
}
