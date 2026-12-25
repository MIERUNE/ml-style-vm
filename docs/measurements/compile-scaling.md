---
type: Measurement
title: "Compilation, planning and optimization scaling"
status: stable
---

# Compilation, planning and optimization scaling

On 2026-12-25 we measured scaling across 23 adversarial expression, style, filter-planning and optimization workloads on macOS arm64 (Rust 1.100.1, release mode) at base commit `1baca00`. Every pass other than second-level `FilterPlan` dispatch scaled linearly (roughly 7–9× for an 8× input growth from 512 to 4,096 items), and worst-case depth-127 text parsing, compilation, evaluation and drop stayed within the default 1 MiB Wasm stack.

## Scaling across compilation and optimization passes

Times are medians in microseconds on macOS arm64. Each row doubles the input width from 64 to 4,096 items (`let_dag_filter_constraints` varies DAG depth from 10 to 40).

| Workload | 64 | 128 | 256 | 512 | 1,024 | 2,048 | 4,096 | 4,096 / 512 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `match_str_unsorted` | 20 | 29 | 56 | 73 | 144 | 351 | 362 | 5.0× |
| `match_num_unsorted` | 4 | 6 | 10 | 21 | 40 | 80 | 166 | 8.0× |
| `step_zoom` | 2 | 3 | 6 | 14 | 26 | 50 | 101 | 7.4× |
| `interp_zoom_cse` | 51 | 95 | 186 | 380 | 759 | 1,552 | 3,208 | 8.4× |
| `case_wide` | 34 | 64 | 98 | 158 | 279 | 549 | 1,072 | 6.8× |
| `in_list_filter` | 9 | 5 | 10 | 20 | 41 | 80 | 155 | 7.8× |
| `ranges_many_cuts` | 22 | 39 | 76 | 146 | 286 | 573 | 1,142 | 7.8× |
| `style_parse_layers` | 168 | 337 | 681 | 1,372 | 2,840 | 5,695 | 11,877 | 8.7× |
| `validate_many_layers` | 109 | 210 | 425 | 869 | 1,736 | 3,680 | 7,986 | 9.2× |
| `lint_many_layers` | 116 | 244 | 484 | 984 | 2,185 | 4,390 | 8,793 | 8.9× |
| `optimize_reorder_match` | 15 | 27 | 51 | 85 | 173 | 341 | 693 | 8.2× |
| `optimize_prune_match` | 36 | 81 | 183 | 570 | 312 | 991 | 1,337 | 2.3× |
| `migrate_legacy_in` | 26 | 19 | 40 | 80 | 159 | 309 | 606 | 7.6× |
| `property_plan_n_props` | 6 | 11 | 21 | 42 | 90 | 178 | 358 | 8.5× |
| `filter_groups_n_layers` | 8 | 15 | 30 | 58 | 116 | 234 | 503 | 8.6× |
| `editor_1edit_on_n_layers` | 3 | 2 | 2 | 2 | 2 | 3 | 3 | 1.1× |
| `editor_n_moves_batch` | 91 | 101 | 232 | 424 | 835 | 1,747 | 3,438 | 8.1× |
| `let_dag_filter_constraints` (depth 10–40) | 126 | 243 | 246 | 263 | 267 | 297 | 310 | 1.2× |

## Second-level `FilterPlan` dispatch scratch reuse

In [the filter planner](../../src/compiler/fused/plan.rs), second-level dispatch previously allocated a fresh `vec![false; filters.len()]` inside every first-level group of 16 or more filters. With `N / 16` groups of 16 two-key filters (`class == c{g}` and `sub == s{s}`), that allocated and zeroed `O(N²)` bytes (16 MiB at 16,384 filters). Reusing one lazily allocated scratch vector across groups and clearing only moved indices keeps total work `O(N)`.

| Filters (`N / 16` groups of 16) | Before (µs) | After (µs) | Change |
| ---: | ---: | ---: | ---: |
| 512 | 449 | 412 | −8.2% |
| 1,024 | 1,062 | 832 | −21.7% |
| 2,048 | 1,807 | 1,531 | −15.3% |
| 4,096 | 4,145 | 3,571 | −13.8% |
| 8,192 | 9,507 | 8,567 | −9.9% |
| 16,384 | 24,052 | 19,028 | −20.9% |

## Wasm 1 MiB stack headroom

We extended `check_stack_headroom` in [the expression conformance suite](../../tests/expression.rs) with a depth-127 `Style::parse_str` case (root, `layers`, layer, `paint`, 121 nested `+` arrays and `["number",["get","x"],0]`, plus rejection at depth 128). Both native 1 MiB threads and `wasm32-unknown-unknown` (scalar and SIMD in Node 26 via [the Wasm test runner](../../scripts/test-wasm.ts)) parse, compile, evaluate and drop all six worst-case inputs without trapping.

## Reproduction

Run the Wasm and native stack headroom tests and the second-level dispatch regression test from the repository root.

```sh
cargo test --locked --test limits second_level_filter_dispatch_reuses_moved_scratch_across_groups
cargo test --locked --release --test expression worst_case_depth_expressions_compile_evaluate_and_drop
node scripts/test-wasm.ts
```

To repeat the `FilterPlan` scaling comparison, construct `N / 16` groups of 16 `["all", ["==", ["get", "class"], "c{g}"], ["==", ["get", "sub"], "s{s}"]]` filters for `N ∈ {512, 1024, 2048, 4096, 8192, 16384}`, time `FilterPlan::new(&filters).scan(&Environment::at_zoom(14.0))` in release mode after one warmup across five rounds, and take the median.
