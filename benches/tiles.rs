//! One phase at a time on independent sets of persistent workers.
//! With internal-filter-profile the same sequence runs once and emits counts only.
#[path = "support/tiles.rs"]
mod tiles;
#[cfg_attr(feature = "internal-filter-profile", allow(dead_code))]
#[path = "support/timing.rs"]
mod timing;
use ml_style_vm::Environment;
use std::hint::black_box;
use tiles::{PAINT, Tiles, Z, parts};
use timing::report;

#[cfg(not(feature = "internal-filter-profile"))]
const COPIES: usize = 64;
#[cfg(feature = "internal-filter-profile")]
const COPIES: usize = 1;

fn phase<T>(name: &str, emit: bool, f: impl FnOnce() -> T) -> T {
    #[cfg(feature = "internal-filter-profile")]
    ml_style_vm::filter_profile::take();
    #[cfg(not(feature = "internal-filter-profile"))]
    let start = timing::now();
    let result = black_box(f());
    #[cfg(not(feature = "internal-filter-profile"))]
    {
        let ns = (timing::now() - start) * 1e6 / COPIES as f64;
        if emit {
            report(&serde_json::json!([name, ns]).to_string());
        }
    }
    #[cfg(feature = "internal-filter-profile")]
    if emit {
        let c = ml_style_vm::filter_profile::take();
        report(
            &serde_json::json!({
                "phase": name, "matcher_inputs":c.matcher_inputs, "matcher_plans":c.matcher_plans,
                "constraint_analyses":c.constraint_analyses, "classified_rows":c.classified_rows,
                "owned_features":c.owned_features, "grouped_hits":c.grouped_hits,
                "tile_hits":c.tile_hits, "grouped_misses":c.grouped_misses,
                "property_rows":c.property_rows, "property_hits":c.property_hits,
                "property_binds":c.property_binds, "property_scans":c.property_scans,
                "property_fixed_scans":c.property_fixed_scans, "property_zoom_prepares":c.property_zoom_prepares,
                "tree_evals":c.tree_evals, "row_cache_enabled":c.row_cache_enabled,
                "row_cache_disabled":c.row_cache_disabled, "property_memo":c.property_memo,
                "bytecode_binds":c.bytecode_binds,
                "vm_calls":c.vm_calls, "vm_bails":c.vm_bails, "nonfinite_results":c.nonfinite_results,
                "instructions":c.instructions, "opcodes":c.opcodes, "branches":c.branches,
                "string_lookups":c.string_lookups, "string_hits":c.string_hits,
                "tag_lookups":c.tag_lookups, "tag_hits":c.tag_hits,
                "specialized_scalar":c.specialized_scalar, "label_calls":c.label_calls
            })
            .to_string(),
        );
    }
    result
}

fn replay(name: &str, data: &Tiles, emit: bool) {
    let env = Environment::at_zoom(Z);
    let plans = phase(&format!("{name}/plans"), emit, || {
        (0..COPIES)
            .map(|_| (data.layers.filter_groups(), data.layers[0].try_property_plan(PAINT).unwrap()))
            .collect::<Vec<_>>()
    });
    let mut scans =
        phase(&format!("{name}/scan"), emit, || plans.iter().map(|(_, p)| p.scan(&env)).collect::<Vec<_>>());
    for (step, rows) in [("cold", &data.a), ("warm", &data.a), ("switch", &data.b), ("return", &data.a)] {
        phase(&format!("{name}/filter/{step}"), emit, || {
            for (groups, _) in &plans {
                let group = groups[0].as_ref().unwrap();
                black_box(group.evaluate_many(&env, black_box(rows), parts));
            }
        });
        phase(&format!("{name}/paint/{step}"), emit, || {
            for scan in &mut scans {
                for feature in black_box(rows) {
                    black_box(scan.evaluate(feature).unwrap());
                }
            }
        });
    }
    // The second interval changes visibility and the filter's zoom stop.
    for (step, z) in [("within", 12.75), ("cross", 13.), ("back", Z)] {
        let env = Environment::at_zoom(z);
        phase(&format!("{name}/filter/{step}"), emit, || {
            for (groups, _) in &plans {
                let group = groups[0].as_ref().unwrap();
                black_box(group.evaluate_many(&env, black_box(&data.a), parts));
            }
        });
    }
}

#[cfg_attr(target_arch = "wasm32", unsafe(no_mangle))]
pub extern "C" fn run_benchmarks() {
    for (name, distinct) in [("roads", false), ("names", true)] {
        let data = Tiles::new(distinct);
        #[cfg(not(feature = "internal-filter-profile"))]
        replay(name, &data, false);
        replay(name, &data, true);
    }
}

fn main() {
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::args().any(|arg| arg == "--bench") {
        run_benchmarks();
    }
}
