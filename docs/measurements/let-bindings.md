---
type: Measurement
title: Compiling wide let expressions
status: stable
---

# Compiling wide let expressions

On 2026-12-25 we compared `0440a06` with a [parser](../../src/parse/bindings.rs) that indexes names in scopes with at least 64 bindings. A reverse scan compares names N(N + 1)/2 times when the body references each of N distinct bindings once. The temporary hash table borrows names and expressions, keeps the last declaration for each name and goes away after parsing the body. Evaluation and archive storage are unchanged.

## Native compilation

Times are microseconds per call to `compile_expression` on macOS arm64 with Rust 1.100.1 in release mode and `internal-testing`. The first two columns of times cover one reference to every binding. The last two cover a body that reads only the first variable.

| Bindings | All, baseline | All, changed | First only, baseline | First only, changed |
| ---: | ---: | ---: | ---: | ---: |
| 4 | 2.361 | 2.383 | 1.466 | 1.478 |
| 32 | 15.916 | 15.927 | 7.906 | 7.963 |
| 64 | 29.708 | 24.864 | 15.437 | 15.864 |
| 128 | 60.063 | 45.375 | 30.750 | 30.916 |
| 256 | 124.916 | 85.084 | 60.000 | 60.521 |
| 512 | 339.646 | 165.812 | 118.792 | 119.875 |
| 1,024 | 1,090.958 | 340.041 | 244.500 | 249.667 |

The index cost 0.43 µs for one read at 64 bindings. At 1,024 bindings it saved 69% when reading every variable. Repeating the last name 1,024 times already took only 333.0 µs with reverse lookup and took 339.0 µs with the index. The threshold is a tuning choice. No new input limit applies.

The [benchmark styles](renderer.md#reproduce-the-traversal) rarely have wide scopes. Americana layer declarations contained 189 `let` expressions with at most four bindings, and Liberty and Positron had none. We expect no frame time benefit on these styles. The SIMD `styles` benchmark changed from 1,754,842 to 1,760,145 bytes raw and from 593,467 to 594,470 bytes compressed with Python gzip level 9.

## Reproduction

Use the wide expression in [the limits tests](../../tests/limits.rs) with binding names `v0` through `v{N-1}`. Bind each to `["+", ["number", ["get", "x"], 0], i]`. Construct the numeric result as a sum of all variables in declaration order. Also measure a sum of N references to the first name, a sum of N references to the last name, a single `["var","v0"]` and the independent expression `["number",["get","x"],0]`.

Build the JSON before timing. Time compilation with the number spec and no global state, passing the result to `black_box` and dropping it after timing. Rotate the five bodies each round. Average `max(1, 128 / N)` calls per body per round, discard four warmups and take the median of 15 rounds. Alternate which build runs first across six pairs of processes and take the median of each build's process medians. For Wasm use separate target directories and `RUSTFLAGS="-C target-feature=+simd128" cargo build --locked --release --target wasm32-unknown-unknown --bench styles`.

## Permanent compilation benchmark

The [compile benchmark](../../benches/support/compile.rs) now includes the all-variable and first-only cases. We repeated the comparison with default features on the same machine. Times are medians in µs per compile. Each percentage is the median of the 20 paired changes.

| Bindings | All, baseline → indexed | Change | First only, baseline → indexed | Change |
| ---: | ---: | ---: | ---: | ---: |
| 4 | 2.228 → 2.243 | +0.7% | 1.380 → 1.382 | +0.2% |
| 64 | 29.385 → 24.104 | −17.8% | 15.021 → 15.490 | +2.4% |
| 256 | 125.979 → 83.938 | −33.6% | 59.166 → 58.188 | −0.8% |
| 1,024 | 1,103.458 → 328.563 | −70.3% | 233.875 → 237.917 | +1.6% |

Run `cargo bench --locked --bench compile` for a single process. For the comparison, use the same benchmark source on `0440a06` and the indexed parser. Build each in a separate target directory with `ML_STYLE_BENCH_SAMPLE=1 cargo build --locked --release --bench compile --message-format=json`. Run the reported executables with `--bench` in 20 pairs, alternating the starting build. Collect the eight `let/` metrics described in [the benchmark guide](../benchmarks.md#style-compilation).

## Separate experiment on evaluation

The interpreter searches active memoized bindings by expression identity. A local prototype built a temporary map from expression pointers to slot indices on entering an outermost `let` with at least 64 memoized bindings. It used the existing reverse search when nested scopes changed the slot count and discarded the map on exit. The parser change does not include this runtime index.

| Bindings | One read each, current → prototype (µs) | Two reads each, current → prototype (µs) |
| ---: | ---: | ---: |
| 64 | 2.034 → 2.126 | 4.098 → 3.286 |
| 128 | 4.048 → 4.275 | 10.744 → 6.443 |
| 256 | 8.164 → 8.702 | 31.935 → 12.944 |
| 512 | 16.414 → 17.534 | 101.529 → 25.719 |
| 1,024 | 32.333 → 34.458 | 344.219 → 52.359 |

The largest repeated-read case took 85% less time. Single reads took 4.5–6.8% longer even though they needed no memoized slots. Some small bytecode controls also moved by 16–20% between builds. These controls make it hard to attribute small changes to the map. The widths above exceed those in the benchmark styles, so this experiment provides no evidence of a rendering speedup.

To repeat the experiment, compare `29d5e12` with the temporary map in [the interpreter](../../src/expr/bindings.rs) in release mode with `internal-testing`. Use the same numeric bindings as above with `x = 1` and widths 4, 32, 64, 128, 256, 512 and 1,024. Sum each variable once or twice consecutively. Before timing, check both `try_evaluate` and `evaluate_tree` against `reads * N * (N + 1) / 2`. Time `4096 / N` calls to `try_evaluate` per round including result destruction and excluding compilation. Discard four warmups and take the median of 15 rounds, then the median of six processes per build with alternating order.
