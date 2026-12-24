---
type: Measurement
title: "Extended expression replay against Style Spec JS"
status: stable
---

# Extended expression replay against Style Spec JS

On 2026-12-22, two [generators](../../examples/expression_replay/generate/extended.rs)
produced 210,000 requests. Both engines compiled 49,366 of 60,000 typed
requests (82%) and 23,802 of 150,000 basic requests (16%). All 4,586
differences reproduced from the reduced inputs with the same failure
signature. Counts are per request, so repeated causes contribute many rows.

## Generators

Both modes use the [expression replay runner](expression-replay/README.md),
including its version check, tagged values and 128-attempt reduction budget.
The original four-context generator remains the default. The two extra modes
use the same six contexts, combining zooms 0 and 5.5 with a point, a line and
a polygon. They supply global state and feature state, missing and null
properties, negative zero, and both numeric and string feature IDs.

- `--generator typed` builds three levels of expressions by result type.
  It covers arithmetic, conversions, state lookups, branching, `let`,
  string and array operations, and linear, exponential and cubic Bézier
  interpolation. A zoom curve can wrap a numeric or color expression.
- `--generator basic` picks operators and property specifications
  independently. It exercises rejection paths, unusual labels, nulls
  and translucent colors converted through arrays.

Both retain the ChaCha seed mapping from `a1e67bc`. The comparison rules
now match the other replay inputs. Numeric tolerances apply only to numbers.
For example, `"01"` and `"1"` differ, as do `"road-01"` and `"road-1"`.
The runner reports each difference individually, including expressions
containing `tan`.

## Results

Base `d30f430`, release profile on macOS arm64, rustc 1.100.1, Node 26.13.0
and `@maplibre/maplibre-gl-style-spec` 27.6.0. Each request contributes to
one of the five outcome columns. The last three columns count differences.

| Mode | Seed | Requests | Matched | Both rejected | Parse | Value | Runtime |
|---|---:|---:|---:|---:|---:|---:|---:|
| typed | 3 | 20,000 | 16,064 | 2,458 | 1,160 | 300 | 18 |
| typed | 4 | 20,000 | 16,221 | 2,332 | 1,153 | 278 | 16 |
| typed | 5 | 20,000 | 16,184 | 2,389 | 1,142 | 267 | 18 |
| basic | 2 | 50,000 | 7,953 | 41,971 | 7 | 59 | 10 |
| basic | 3 | 50,000 | 7,856 | 42,071 | 10 | 57 | 6 |
| basic | 4 | 50,000 | 7,785 | 42,130 | 9 | 65 | 11 |

All 3,481 parse differences compiled in Rust and produced the JS error
`Branch labels must be unique.` Reduction used 128,787 attempts in total.
Five requests reached the limit. Replaying a report can reduce its input
further. The comparison preserves actual values and error messages while
allowing a case index or an error path to move.

The [six separate controls](expression-replay/edge-cases.jsonl) illustrate
specific outcomes. They are excluded from the table.

| Expression or operation | Rust | Style Spec JS |
|---|---|---|
| `get` on absent `__proto__` | null | empty object |
| `has` on absent `__proto__` | false | true |
| `match` with a single `__proto__` label | compiles | duplicate label error |
| Round-trip `#ff000080` through an RGBA array | red 255 | red 508.0078125 |
| `tan(tan(1.5))` | 27.962463501397636 | 27.96246350139624 |
| `concat("tan=", tan(1))` | `tan=1.557407724654902` | `tan=1.5574077246549023` |

The last two results can depend on the host math libraries. Generated
differences also include near-zero HCL channels, their string representations
and arithmetic that amplifies small errors. These controls do not classify
every value or runtime difference.

## Reproduce

Set `ML_STYLE_SPEC` to the installed package directory as in the
[replay instructions](expression-replay/README.md#reproduce-from-a-source-checkout).
Comparisons exit with 1 when differences are found and 2 on setup or input
errors. Save the reports and pass them back to the same executable.

```sh
cargo test --locked -p ml-style-vm --example expression_replay -- --include-ignored
cargo build --locked --release -p ml-style-vm --example expression_replay
run=target/release/examples/expression_replay

for seed in 3 4 5
do
    "$run" --generate 20000 --generator typed --seed "$seed" --compare > "typed-$seed.jsonl"
    "$run" --compare < "typed-$seed.jsonl"
done
for seed in 2 3 4
do
    "$run" --generate 50000 --generator basic --seed "$seed" --compare > "basic-$seed.jsonl"
    "$run" --compare < "basic-$seed.jsonl"
done
"$run" --compare < docs/measurements/expression-replay/edge-cases.jsonl
```

Each generated report records `generator`, `seed` and the one-based
`request` number. To recover the original full request, use the same
generation arguments without `--compare` and read that line.
