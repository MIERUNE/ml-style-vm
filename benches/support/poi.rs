//! Fixture-only control for Americana's three visible POI filters at z14.
use crate::timing::{now, report};
use ml_style_vm::{
    EvalContext, Feature, Properties, Value,
    analysis::{Dependencies, PropertyKeys},
    style::Layer,
};
use std::hint::black_box;

pub fn profile<T>(layers: &[&Layer], fs: &[Feature], z: f64, baseline: impl Fn() -> T, rest: impl Fn()) {
    assert_eq!(layers.len(), 3);
    let ctx = EvalContext::at_zoom(z);
    let filters: Vec<_> = layers.iter().map(|l| l.filter().unwrap()).collect();
    for f in &filters {
        assert!((Dependencies::FEATURE_PROPERTIES | Dependencies::ZOOM).contains(f.dependencies()));
        let PropertyKeys::Known(keys) = f.property_keys() else { panic!() };
        assert!(keys.iter().all(|s| matches!(s.as_str(), "class" | "subclass")));
    }
    let tree = layers.iter().position(|l| l.id() == "poi").unwrap();
    let eval = |i: usize, f: &Feature| matches!(filters[i].evaluate(&ctx.clone().with_feature(f)), Value::Bool(true));
    let Properties::Tags(t) = &fs[0].properties else { panic!() };
    let table = t.table();
    assert!(table.values().len() < 65535);
    assert!(
        fs.iter().all(|f| matches!(&f.properties, Properties::Tags(t) if std::sync::Arc::ptr_eq(table, t.table())))
    );
    let slots = || {
        table
            .keys()
            .map(|k| match k {
                "class" => 0,
                "subclass" => 1,
                _ => 2,
            })
            .collect::<Vec<_>>()
    };
    let key = |f: &Feature, slots: &[usize]| {
        let Properties::Tags(t) = &f.properties else { panic!() };
        let mut ids = [0u32; 3];
        for (k, v) in t.pairs() {
            ids[slots[k as usize]] = v + 1;
        }
        ids[0] | (ids[1] << 16)
    };
    let mapping = slots();
    let mut seen = std::collections::HashSet::new();
    let unique: Vec<_> = fs.iter().filter(|f| seen.insert(key(f, &mapping))).collect();
    let delimited = unique
        .iter()
        .filter(|f| f.properties.get("subclass").is_some_and(|v| v.as_str().is_some_and(|s| s.contains(';'))))
        .count();
    // Compare required string equalities directly against the dictionary.
    // A non-exact hit must still pass the complete predicate.
    let gates = filters
        .iter()
        .map(|f| {
            let eq = f.filter_equality()?;
            Some((if eq.key == "class" { 0 } else { 16 }, eq.value.as_str()?, eq.exact))
        })
        .collect::<Vec<_>>();
    let gates: [_; 3] = gates.try_into().unwrap();
    let test = |i: usize, k: u32, f: &Feature, guard: bool| {
        if guard && let Some((shift, expected, exact)) = gates[i] {
            let id = (k >> shift) & 0xffff;
            if id == 0 || table.value(id - 1).and_then(|v| v.as_str()) != Some(expected) {
                return false;
            }
            if exact {
                return true;
            }
        }
        eval(i, f)
    };
    // Evaluate all three predicates on the first occurrence of a pair.
    // Rebuild per call, including the dictionary key mapping and output lists.
    let run = |guard: bool| {
        let slots = slots();
        let mut cache = vec![(u32::MAX, 0u8); 1024];
        let mut out = [Vec::new(), Vec::new(), Vec::new()];
        for (i, f) in fs.iter().enumerate() {
            let k = key(f, &slots);
            let slot = &mut cache[(k.wrapping_mul(0x9e3779b9) >> 22) as usize];
            if slot.0 != k {
                let mask = u8::from(test(0, k, f, guard))
                    | (u8::from(test(1, k, f, guard)) << 1)
                    | (u8::from(test(2, k, f, guard)) << 2);
                *slot = (k, mask);
            }
            if slot.1 == 0 {
                continue;
            }
            for (j, row) in out.iter_mut().enumerate() {
                if slot.1 & (1 << j) != 0 {
                    row.push(i)
                }
            }
        }
        out
    };
    for guard in [false, true] {
        for (j, row) in run(guard).iter().enumerate() {
            assert!(row.iter().copied().eq(fs.iter().enumerate().filter_map(|(i, f)| eval(j, f).then_some(i))));
        }
    }
    let tags = time(|| fs.iter().fold(0u32, |a, f| a.wrapping_add(key(f, &mapping))));
    let lookup = time(|| {
        unique
            .iter()
            .map(|f| black_box((f.properties.get("class"), f.properties.get("subclass"))))
            .fold(0, |n, (a, b)| n + usize::from(a.is_some()) + usize::from(b.is_some()))
    });
    let predicate = time(|| unique.iter().filter(|f| eval(tree, f)).count());
    let mut samples: [Vec<f64>; 5] = std::array::from_fn(|_| Vec::new());
    for round in 0..5 {
        for step in 0..5 {
            let index = (round + step) % 5;
            samples[index].push(match index {
                0 => time(&baseline),
                1 => time(|| run(false)),
                2 => time(|| run(true)),
                3 => time(|| {
                    rest();
                    baseline()
                }),
                _ => time(|| {
                    rest();
                    run(true)
                }),
            });
        }
    }
    let [base, combined, guarded, all, trial] = samples.map(|mut s| {
        s.sort_by(f64::total_cmp);
        s[2]
    });
    report(&format!(
        "POI rows={} unique={} semicolon={delimited} tags={tags:.2} lookup={lookup:.2} predicate={predicate:.2} base={base:.2} combined={combined:.2} guarded={guarded:.2} all={all:.2} trial={trial:.2} us",
        fs.len(),
        unique.len()
    ));
}

fn time<T>(mut f: impl FnMut() -> T) -> f64 {
    let mut samples = Vec::new();
    for i in 0..81 {
        let start = now();
        for _ in 0..16 {
            drop(black_box(f()));
        }
        if i >= 20 {
            samples.push((now() - start) * 1000. / 16.);
        }
    }
    samples.sort_by(f64::total_cmp);
    samples[30]
}
