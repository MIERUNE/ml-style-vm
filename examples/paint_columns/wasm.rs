//! Wasm driver for benches/paint-delivery.ts. All views expire at the end of receive.
use super::{Environment, Job, PaintColumn, PaintMode, Style, mvt, select};

#[link(wasm_import_module = "bench")]
unsafe extern "C" {
    fn read(ptr: *mut u8, len: usize);
    fn now() -> f64;
    fn receive(table: *const u32, len: usize, n: usize, copy: bool) -> f64;
    fn sample(n: usize, round: i32, mode: i32, copy: bool, eval: f64, output: f64);
}

#[unsafe(no_mangle)]
pub extern "C" fn run(len: usize, offset: usize, warmup: i32, rounds: i32) {
    let mut input = vec![0; len];
    // SAFETY: the host writes the concatenated style and tile to exactly len bytes.
    unsafe { read(input.as_mut_ptr(), len) };
    let style = Style::parse_lenient(serde_json::from_slice::<serde_json::Value>(&input[..offset]).unwrap());
    let tile = mvt::Input::decode(&input[offset..], "openmaptiles".into(), 14.);
    compare::<1>(&style, &tile, warmup, rounds);
    compare::<2>(&style, &tile, warmup, rounds);
}

fn compare<const N: usize>(style: &Style, tile: &mvt::Input, warmup: i32, rounds: i32) {
    let mut selected = select::<N>(style, tile);
    let mut jobs: Vec<_> = selected.iter_mut().map(Job::new).collect();
    if jobs.is_empty() {
        return;
    }
    let endpoints = std::array::from_fn(|i| Environment::at_zoom(tile.zoom + i as f64));
    for job in &mut jobs {
        job.verify(&endpoints);
    }

    let mut table = Vec::new();
    let clock = || unsafe { now() };
    for round in -warmup..rounds {
        // Alternate delivery order. Rotate producers and reverse them on odd rounds.
        for copy in [round & 1 != 0, round & 1 == 0] {
            for i in 0..3 {
                let forward = (round & 1 == 0) ^ copy;
                let mode = (round + warmup + if forward { i } else { 2 - i }) % 3;
                let start = clock();
                for job in &mut jobs {
                    match mode {
                        0 => job.scan::<true>(&endpoints),
                        1 => job.typed(&endpoints[0], PaintMode::Values),
                        _ => job.typed(&endpoints[0], PaintMode::Direct),
                    }
                }
                let evaluated = clock();
                table.clear();
                for column in jobs.iter().flat_map(|job| &job.columns) {
                    let words = match column {
                        PaintColumn::Number(v) => v.as_flattened(),
                        PaintColumn::Color(v) => v.as_flattened().as_flattened(),
                    };
                    table.extend([words.as_ptr() as u32, words.len() as u32]);
                }
                // SAFETY: one synchronous call per tile. The host reads only the
                // advertised ranges and retains no view into the guest's memory.
                let end = unsafe { receive(table.as_ptr(), table.len(), N, copy) };
                unsafe { sample(N, round, mode, copy, evaluated - start, end - evaluated) };
            }
        }
    }
}
