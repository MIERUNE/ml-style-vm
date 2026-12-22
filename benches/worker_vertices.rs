//! Wasm side of worker-vertices.mjs. The host owns GL JS geometry and the delivered buffers.
fn main() {}

#[cfg(target_arch = "wasm32")]
#[path = "../tests/support/allocations.rs"]
mod allocations;
#[cfg(target_arch = "wasm32")]
#[path = "support/mvt.rs"]
mod mvt;
#[cfg(target_arch = "wasm32")]
#[path = "support/worker_paint.rs"]
mod paint;
#[cfg(target_arch = "wasm32")]
#[path = "support/worker_mvt.rs"]
mod worker_mvt;

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::{
        allocations, mvt,
        paint::{Buffer, Plan, draw_order},
        worker_mvt,
    };
    use ml_style_vm::{
        Environment, Feature,
        internal_testing::{PaintMode, PaintScan},
        plan::FilterGroup,
        style::{CompiledLayers, Key, Style},
    };
    use std::collections::{BTreeMap, HashMap};

    #[derive(Clone, Copy)]
    #[repr(u32)]
    enum Mode {
        Fresh,
        Reuse,
        Shared,
        Direct,
        LastUse,
        Stream,
        Reread,
        FirstFit,
        Longest,
    }

    #[link(wasm_import_module = "worker")]
    unsafe extern "C" {
        fn input_len(i: usize) -> usize;
        fn read(i: usize, dst: *mut u8, len: usize);
        fn now() -> f64;
        fn begin(i: usize, mode: Mode);
        fn needs_attributes(layer: usize) -> bool;
        fn index(
            layer: usize,
            extent: u32,
            spans: *const [u32; 3],
            len: usize,
            dictionary: *const u8,
            bytes: usize,
            numbers: *const f64,
            values: usize,
            tags: *const u32,
            words: usize,
        );
        fn geometry(layer: usize, ids: *const usize, ends: *mut usize, len: usize);
        fn receive(layer: usize, key: *const u8, n: usize, words: *const u32, len: usize);
        fn finish();
        fn verify();
        fn begin_heap_pass(mode: Mode) -> bool;
        fn begin_transfer_pass() -> bool;
        fn allocated(mode: Mode, stage: usize, calls: usize, bytes: usize);
        fn sample(mode: Mode, decode: f64, select: f64, geometry: f64, paint: f64, total: f64);
    }

    fn input(i: usize) -> Vec<u8> {
        // SAFETY: the synchronous host fills exactly this slice and retains no guest views.
        unsafe {
            let mut bytes = vec![0; input_len(i)];
            read(i, bytes.as_mut_ptr(), bytes.len());
            bytes
        }
    }

    struct Bucket<'a> {
        rows: &'a [Feature],
        ids: Vec<usize>,
        ends: Vec<usize>,
    }

    fn select<'a>(
        layers: &CompiledLayers,
        groups: &[Option<FilterGroup>],
        env: &Environment,
        tile: &'a mvt::Input,
    ) -> Vec<Option<Bucket<'a>>> {
        let mut batches = HashMap::new();
        layers
            .iter()
            .enumerate()
            .map(|(i, layer)| {
                if layer.source() != Some(&tile.source) || layer.layout_zoom_group_index() != i {
                    return None;
                }
                let rows = tile.layers.get(layer.source_layer().unwrap())?;
                let ungrouped;
                let hits = if let Some(group) = &groups[i] {
                    let matches = batches.entry(group.index()).or_insert_with(|| {
                        group.evaluate_many(env, rows, |f| (&f.properties, f.geometry_type.unwrap()))
                    });
                    matches.features_for(group)
                } else {
                    ungrouped = (0..rows.len())
                        .filter(|&j| {
                            layer.filter().is_none_or(|f| f.evaluate(&env.context().with_feature(&rows[j])).is_truthy())
                        })
                        .collect::<Vec<_>>();
                    &ungrouped
                };
                if hits.is_empty() {
                    return None;
                }
                let ids = draw_order(layer, env, rows, hits);
                Some(Bucket { rows, ends: vec![0; ids.len()], ids })
            })
            .collect()
    }

    // The first visit in reverse draw order is the final consumer. Use
    // the existing end slots as input flags until JS writes the vertex
    // ends. Each bucket references a row at most once. The slice identity
    // distinguishes source layers even when MVT feature IDs coincide.
    fn mark_last_uses(buckets: &mut [Option<Bucket>]) {
        let mut seen = HashMap::new();
        for bucket in buckets.iter_mut().rev().flatten() {
            let visited = seen.entry(bucket.rows.as_ptr()).or_insert_with(|| vec![false; bucket.rows.len()]);
            for (&id, end) in bucket.ids.iter().zip(&mut bucket.ends) {
                *end = usize::from(!std::mem::replace(&mut visited[id], true));
            }
        }
    }

    struct Writer<'a, const N: usize> {
        plan: &'a Plan<N>,
        env: &'a Environment<'a>,
        scan: Option<PaintScan<'a, N>>,
    }

    impl<'a, const N: usize> Writer<'a, N> {
        fn prepare(plans: &'a [Option<Plan<N>>], env: &'a Environment<'a>) -> Vec<Option<Self>> {
            plans.iter().map(|p| p.as_ref().map(|plan| Self { plan, env, scan: None })).collect()
        }

        fn emit(&mut self, i: usize, bucket: &Bucket, reuse: bool) {
            let mut buffers = self.plan.buffers(bucket.ids.len());
            let mut columns: Vec<_> = buffers.iter_mut().map(Buffer::column).collect();
            let rows = bucket.ids.iter().map(|&j| (&bucket.rows[j], None));
            let mut fresh = None;
            let slot = if reuse { &mut self.scan } else { &mut fresh };
            let scan = slot.get_or_insert_with(|| PaintScan::new(&self.plan.properties, self.env));
            scan.write(None, rows, PaintMode::Direct, &mut columns);

            let vertices = *bucket.ends.last().unwrap();
            for (key, buffer) in self.plan.keys.iter().zip(buffers) {
                let bits = buffer.bits();
                let stride = bits.len() / bucket.ids.len();
                let mut words = Vec::with_capacity(vertices * stride);
                for (&end, row) in bucket.ends.iter().zip(bits.chunks_exact(stride)) {
                    let stop = end * stride;
                    assert!(stop >= words.len());
                    while words.len() < stop {
                        words.extend_from_slice(row);
                    }
                }
                let name = key.name();
                // SAFETY: receive copies the advertised bytes before these slices expire.
                unsafe { receive(i, name.as_ptr(), name.len(), words.as_ptr(), words.len()) };
            }
        }
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn run(count: usize, warmup: usize, rounds: usize, experiment: u32, variant: usize) {
        let style: serde_json::Value = serde_json::from_slice(&input(0)).unwrap();
        let layers = Style::parse(style).unwrap().into_parts().layers;
        let groups = layers.filter_groups();
        let selected: BTreeMap<_, _> = layers.iter().enumerate().map(|(i, l)| (l.source_layer().unwrap(), i)).collect();
        let dynamic: Vec<_> = layers.iter().enumerate().map(|(i, _)| unsafe { needs_attributes(i) }).collect();
        let tiles: Vec<_> = (1..=count).map(input).collect();
        let env = Environment::at_zoom(14.);
        let zero = Environment::at_zoom(0.);
        let source: Vec<_> = layers.iter().map(Plan::<1>::new).collect();
        let composite: Vec<_> = layers.iter().map(Plan::<2>::new).collect();
        let mut singles = Writer::prepare(&source, &zero);
        let mut pairs = Writer::prepare(&composite, &env);
        let clock = || unsafe { now() };
        let mut pass = |mode: Mode, timed: bool, count: bool| {
            let reuse = !matches!(mode, Mode::Fresh);
            let mut elapsed = [0.; 4];
            let mut requests = [(0, 0); 4];
            let mut previous = (0, 0);
            let mut mark = |stage: usize| {
                if count {
                    let current = allocations::snapshot();
                    requests[stage].0 += current.0 - previous.0;
                    requests[stage].1 += current.1 - previous.1;
                    previous = current;
                }
            };
            let t0 = clock();
            for (t, bytes) in tiles.iter().enumerate() {
                let start = clock();
                unsafe { begin(t, mode) };
                let tile = match mode {
                    Mode::Fresh | Mode::Reuse => mvt::Input::decode(bytes, "openmaptiles".into(), 14.),
                    Mode::Shared
                    | Mode::Direct
                    | Mode::LastUse
                    | Mode::Stream
                    | Mode::Reread
                    | Mode::FirstFit
                    | Mode::Longest => {
                        worker_mvt::decode(bytes, &selected, |slot, extent, spans, rows| {
                            let a = worker_mvt::attributes(rows, dynamic[slot]);
                            // SAFETY: index consumes or copies every guest slice before returning.
                            unsafe {
                                index(
                                    slot,
                                    extent,
                                    spans.as_ptr(),
                                    spans.len(),
                                    a.dictionary.as_ptr(),
                                    a.dictionary.len(),
                                    a.numbers.as_ptr(),
                                    a.numbers.len(),
                                    a.tags.as_ptr(),
                                    a.tags.len(),
                                )
                            }
                        })
                    }
                };
                let decoded = clock();
                mark(0);
                let mut buckets = select(&layers, &groups, &Environment::at_zoom(tile.zoom), &tile);
                if matches!(mode, Mode::LastUse | Mode::Stream | Mode::Reread | Mode::FirstFit | Mode::Longest) {
                    mark_last_uses(&mut buckets);
                }
                let selected = clock();
                mark(1);
                for (i, bucket) in buckets.iter_mut().enumerate() {
                    if let Some(b) = bucket {
                        // SAFETY: each ID produces one end. Both slices stay live across the call.
                        unsafe { geometry(i, b.ids.as_ptr(), b.ends.as_mut_ptr(), b.ids.len()) };
                    }
                }
                let built = clock();
                mark(2);
                for (i, layer) in layers.iter().enumerate() {
                    if let Some(b) = &buckets[layer.layout_zoom_group_index()] {
                        if let Some(writer) = &mut singles[i] {
                            writer.emit(i, b, reuse)
                        }
                        if let Some(writer) = &mut pairs[i] {
                            writer.emit(i, b, reuse)
                        }
                    }
                }
                unsafe { finish() };
                mark(3);
                elapsed[0] += decoded - start;
                elapsed[1] += selected - decoded;
                elapsed[2] += built - selected;
                elapsed[3] += clock() - built;
            }
            if timed {
                let [decode, select, build, paint] = elapsed;
                unsafe { sample(mode, decode, select, build, paint, clock() - t0) };
            }
            requests
        };
        let modes: &[Mode] = match experiment {
            0 => &[Mode::Fresh, Mode::Reuse],
            1 => &[Mode::Reuse, Mode::Shared, Mode::Direct],
            2 => &[Mode::Reuse, Mode::Direct, Mode::LastUse],
            3 => &[Mode::LastUse, Mode::Stream, Mode::Reread],
            4 | 5 => &[Mode::Stream, Mode::FirstFit, Mode::Longest],
            _ => unreachable!(),
        };
        // In the shared atlas diagnostic the host awaits one reply per
        // tile after all Wasm borrows have ended. Keep it out of timings.
        if experiment == 5 {
            assert_eq!(count, 1);
            unsafe { verify() };
            pass(modes[variant], false, false);
            return;
        }
        for &mode in modes {
            unsafe { verify() };
            pass(mode, false, false);
        }
        // Alternate pairs or cycle through all six permutations of a triple.
        for r in 0..warmup + rounds {
            for j in 0..modes.len() {
                let pos = if modes.len() == 3 && r % 6 >= 3 { 2 - j } else { j };
                pass(modes[(r + pos) % modes.len()], r >= warmup, false);
            }
        }
        for &mode in modes {
            let mut requests = [(0, 0); 4];
            let total = allocations::measure("traversal", || requests = pass(mode, false, true));
            for (stage, (calls, bytes)) in requests.into_iter().chain([total]).enumerate() {
                unsafe { allocated(mode, stage, calls, bytes) };
            }
        }
        // Forced host collections must stay outside timing and allocation counts.
        for &mode in modes {
            if unsafe { begin_heap_pass(mode) } {
                pass(mode, false, false);
            }
        }
        // Queuing owned payloads across tiles would distort the heap samples.
        if experiment == 2 && unsafe { begin_transfer_pass() } {
            pass(Mode::LastUse, false, false);
        }
    }
}
