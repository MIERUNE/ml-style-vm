// Loaded inside the original probe module to reuse exactly the same predicate compiler.
use super::*;
use ml_style_vm::style::CompiledLayers;

fn stream(plan: &Plan, fs: &[Feature], roots: &[usize]) -> Vec<Vec<usize>> {
    let Properties::Tags(t) = &fs[0].properties else { panic!() };
    let table = t.table();
    let mut keys: Vec<_> =
        table.keys().map(|k| plan.delta.get(k).map(|rule| (rule, vec![u64::MAX; table.values().len()]))).collect();
    let mut geometry = [None; 4];
    let geo = &plan.groups["$geometry"];
    let mut tmp = vec![0u64; 64 + plan.ops.len()];
    let mut rows = vec![Vec::new(); roots.len()];
    for (block, chunk) in fs.chunks(64).enumerate() {
        tmp[..64].fill(0);
        for (i, f) in chunk.iter().enumerate() {
            let Properties::Tags(tags) = &f.properties else { panic!() };
            let mut bits = *geometry[f.geometry_type.unwrap() as usize].get_or_insert_with(|| eval(geo, f));
            for (k, v) in tags.pairs() {
                if let Some((rule, memo)) = &mut keys[k as usize] {
                    let entry = &mut memo[v as usize];
                    if *entry == u64::MAX {
                        *entry = rule.lookup(table.value(v).unwrap());
                    }
                    bits ^= *entry;
                }
            }
            while bits != 0 {
                tmp[bits.trailing_zeros() as usize] |= 1 << i;
                bits &= bits - 1;
            }
        }
        let mut inverse = plan.missing;
        while inverse != 0 {
            let j = inverse.trailing_zeros() as usize;
            tmp[j] = !tmp[j];
            inverse &= inverse - 1;
        }
        for (j, &op) in plan.ops.iter().enumerate() {
            tmp[64 + j] = match op {
                Op::And(a, b) => tmp[a] & tmp[b],
                Op::Or(a, b) => tmp[a] | tmp[b],
                Op::Not(a) => !tmp[a],
            };
        }
        let valid = u64::MAX >> (64 - chunk.len());
        for (&r, row) in roots.iter().zip(&mut rows) {
            let mut bits = tmp[r] & valid;
            while bits != 0 {
                row.push(64 * block + bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
    }
    rows
}

pub(super) fn measure(doc: &J, name: &str, tiles: &[Vec<Feature>], ctx: &EvalContext<'_>, plan: &Plan, ids: &[&str]) {
    let (compiled, _) = CompiledLayers::compile(doc);
    let groups = compiled.filter_groups();
    let visible: Vec<_> = ids
        .iter()
        .map(|id| {
            let index = compiled.iter().position(|l| l.id() == *id).unwrap();
            groups[index].as_ref().unwrap()
        })
        .collect();
    let group = visible[0];
    assert!(visible.iter().all(|g| g.index() == group.index()));
    let baseline =
        |fs: &[Feature]| group.evaluate_many(ctx.environment(), fs, |f| (&f.properties, f.geometry_type.unwrap()));
    let mut roots = Vec::new();
    let slots: Vec<_> = plan
        .roots
        .iter()
        .map(|&r| {
            if let Some(i) = roots.iter().position(|&v| v == r) {
                i
            } else {
                roots.push(r);
                roots.len() - 1
            }
        })
        .collect();
    let mut count = 0;
    let mut distinct = 0;
    let mut empty = 0;
    let mut top = 0;
    for fs in tiles {
        let expected = baseline(fs);
        let full = lists(&plan.combine(&plan.prepare(fs, true), fs.len()), fs.len());
        let blocked = stream(plan, fs, &plan.roots);
        let compact = stream(plan, fs, &roots);
        assert_eq!(full, blocked);
        for (i, g) in visible.iter().enumerate() {
            assert_eq!(expected.features_for(g), full[i]);
            assert_eq!(compact[slots[i]], full[i]);
            count += full[i].len();
            empty += usize::from(full[i].is_empty());
        }
        distinct += expected.union().len();
        top = top.max(fs.len().div_ceil(64) * (64 + plan.roots.len()) + 64 + plan.ops.len());
    }
    println!(
        "{name} roots={} unique={} hits={count} distinct={distinct} empty={empty} full_bytes={} stream_bytes={}",
        plan.roots.len(),
        roots.len(),
        8 * top,
        8 * (64 + plan.ops.len())
    );
    for r in 0..48 {
        for k in 0..4 {
            let mode = (r + k) % 4;
            let now = Instant::now();
            for _ in 0..5 {
                for fs in tiles {
                    if mode == 0 {
                        let got = baseline(fs);
                        for g in &visible {
                            black_box(got.features_for(g));
                        }
                    } else {
                        let rows = match mode {
                            1 => lists(&plan.combine(&plan.prepare(fs, true), fs.len()), fs.len()),
                            2 => stream(plan, fs, &plan.roots),
                            _ => stream(plan, fs, &roots),
                        };
                        for (i, &slot) in slots.iter().enumerate() {
                            black_box(rows[if mode == 3 { slot } else { i }].as_slice());
                        }
                    }
                }
            }
            let ns = now.elapsed().as_nanos() / 5;
            if r >= 8 {
                println!("{name},{mode},{ns}");
            }
        }
    }
}
