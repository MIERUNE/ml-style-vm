//! Replay each layer's nonempty buckets in input order at a fixed display zoom.
use super::{Environment, Job, PaintMode, Style, allocations, median, mvt, select};
use ml_style_vm::internal_testing::PaintScan;
use std::{collections::BTreeMap, hint::black_box, time::Instant};

fn write<const N: usize>(job: &mut Job<'_, N>, scan: &mut PaintScan<'_, N>) {
    let rows = job.ids.iter().map(|&id| (&job.features[id], None));
    scan.write(None, rows, PaintMode::Direct, &mut job.columns);
}

pub(super) fn compare<const N: usize>(style: &Style, tiles: &[mvt::Input]) {
    let mut selected: Vec<_> = tiles.iter().flat_map(|tile| select::<N>(style, tile)).collect();
    if selected.is_empty() {
        return;
    }
    let mut layers = BTreeMap::<_, Vec<_>>::new();
    let buckets = selected.len();
    for selection in &mut selected {
        layers.entry(selection.layer_id).or_default().push(Job::new(selection));
    }
    let endpoints = std::array::from_fn(|i| Environment::at_zoom(tiles[0].zoom + i as f64));
    let mut bytes = 0;
    for jobs in layers.values_mut() {
        let plan = jobs[0].plan;
        let mut scan = PaintScan::new(plan, &endpoints[0]);
        for job in jobs {
            job.scan::<true>(&endpoints);
            let expected = job.take_bits();
            bytes += expected.len() * size_of::<f32>();
            write(job, &mut PaintScan::new(plan, &endpoints[0]));
            assert_eq!(job.take_bits(), expected);
            write(job, &mut scan);
            assert_eq!(job.take_bits(), expected);
        }
    }
    println!("endpoints {N}, layers {}, buckets {buckets}, {bytes} bytes checked", layers.len());

    let mut run = |reuse: bool| {
        for jobs in layers.values_mut() {
            let plan = jobs[0].plan;
            let mut scan = None;
            for job in jobs {
                if !reuse {
                    scan = None;
                }
                write(job, scan.get_or_insert_with(|| PaintScan::new(plan, &endpoints[0])));
                black_box(&job.columns);
            }
        }
    };
    allocations::measure("per bucket", || run(false));
    allocations::measure("per layer", || run(true));
    let mut pairs = Vec::new();
    for round in 0..121 {
        let mut pair = [0.; 2];
        for i in [round % 2, 1 - round % 2] {
            let start = Instant::now();
            run(i == 1);
            pair[i] = start.elapsed().as_secs_f64() * 1e6;
        }
        if round >= 20 {
            pairs.push(pair);
        }
    }
    let [fresh, reused] = [0, 1].map(|i| median(pairs.iter().map(|s| s[i]).collect()));
    let change = median(pairs.iter().map(|s| 100. * (s[1] / s[0] - 1.)).collect());
    println!("us/batch: per bucket {fresh:.2}, per layer {reused:.2}, paired {change:+.2}%");
}
