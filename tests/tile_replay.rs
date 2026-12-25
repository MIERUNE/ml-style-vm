//! Check a whole operation sequence, including returns to a previous dictionary.
#[path = "../benches/support/tiles.rs"]
mod tiles;
use ml_style_vm::{Environment, EvalContext};
use tiles::{PAINT, Tiles, Z, parts};

#[test]
fn reused_scans_match_scalar_through_dictionary_and_zoom_round_trips() {
    for distinct in [false, true] {
        let Tiles { layers, a, b } = Tiles::new(distinct);
        let groups = layers.filter_groups();
        let group = groups[0].as_ref().unwrap();
        let plan = layers[0].try_property_plan(PAINT).unwrap();
        for (display, filter) in [(Z, Z), (12.75, 12.), (13., 12.), (13., 13.), (Z, Z)] {
            let env = Environment::at_zoom(display).with_filter_zoom(filter);
            let mut scan = plan.scan(&env);
            for (step, rows) in [&a, &a, &b, &a].into_iter().enumerate() {
                let matches = group.evaluate_many(&env, rows, parts);
                for (i, layer) in layers.iter().enumerate() {
                    let member = groups[i].as_ref().unwrap();
                    assert_eq!(group.index(), member.index());
                    let expected: Vec<_> = rows
                        .iter()
                        .enumerate()
                        .filter_map(|(j, f)| {
                            let ctx = EvalContext::at_zoom(filter).with_feature(f);
                            (!layer.is_hidden(&EvalContext::at_zoom(display))
                                && layer.filter().unwrap().evaluate(&ctx).is_truthy())
                            .then_some(j)
                        })
                        .collect();
                    assert_eq!(
                        matches.features_for(member),
                        expected,
                        "distinct={distinct}, step={step}, layer={i}, zooms={display}/{filter}"
                    );
                }
                for (j, f) in rows.iter().enumerate() {
                    let ctx = EvalContext::at_zoom(display).with_feature(f);
                    let row = scan.evaluate(f).unwrap();
                    assert_eq!(row.len(), PAINT.len());
                    for (value, key) in row.iter().zip(PAINT) {
                        let expected = layers[0].paint(key).evaluate(&ctx);
                        assert!(
                            value.structural_eq(&expected),
                            "distinct={distinct}, step={step}, row={j}, key={key:?}, zoom={display}: {value:?} != {expected:?}"
                        );
                    }
                }
            }
        }
    }
}

#[cfg(feature = "internal-filter-profile")]
#[test]
fn warm_scan_avoids_rebuilding_the_plan_and_owning_rows() {
    use ml_style_vm::filter_profile::take;
    let Tiles { layers, a, b } = Tiles::new(false);
    let groups = layers.filter_groups();
    let group = groups[0].as_ref().unwrap();
    let env = Environment::at_zoom(Z);
    let plan = layers[0].try_property_plan(PAINT).unwrap();
    let mut scan = plan.scan(&env);
    let mut run = |rows: &[ml_style_vm::Feature]| {
        take();
        let _ = group.evaluate_many(&env, rows, parts);
        for f in rows {
            scan.evaluate(f).unwrap();
        }
        take()
    };
    let first = run(&a);
    assert_eq!(first.matcher_inputs, a.len());
    assert_eq!(first.property_rows, a.len());
    assert!(first.matcher_plans > 0 && first.constraint_analyses > 0);
    assert_eq!(first.owned_features, 0);
    assert!(first.grouped_misses > 0 && first.grouped_misses < a.len());
    assert_eq!(first.tile_hits, 0);
    assert_eq!(first.grouped_misses + first.grouped_hits, a.len());
    assert!(first.before_dispatch > 0);
    assert!(first.property_binds > 0);
    assert!(first.tag_hits > 0 && first.tag_hits < first.tag_lookups);
    assert_eq!(first.instructions, first.opcodes.values().sum::<usize>());
    assert!(first.opcodes["ReturnMask"] > 0);
    assert_eq!(first.vm_bails, 0);
    let warm = run(&a);
    assert_eq!((warm.matcher_plans, warm.constraint_analyses, warm.owned_features, warm.property_binds), (0, 0, 0, 0));
    assert_eq!(warm.grouped_misses, 0);
    assert_eq!(warm.tile_hits, first.grouped_misses);
    assert_eq!(warm.grouped_hits, first.grouped_hits);
    assert_eq!(warm.grouped_hits + warm.tile_hits, a.len());
    assert_eq!(warm.property_hits, a.len());
    assert_eq!((warm.property_scans, warm.tree_evals), (0, 0));
    assert_eq!((warm.tag_lookups, warm.vm_calls), (0, 0));
    assert_eq!(run(&b).property_binds, 1);
    assert_eq!(run(&a).property_binds, 1);
    assert_eq!(take().matcher_inputs, 0);
    let _ = group.evaluate_many(&Environment::at_zoom(12.75), &a, parts);
    let within = take();
    assert_eq!((within.matcher_plans, within.constraint_analyses), (0, 0));
}
