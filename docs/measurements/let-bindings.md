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
