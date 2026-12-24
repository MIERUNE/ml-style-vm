---
type: Measurement
title: "Differential expression replay"
status: stable
---

# Differential expression replay

On 2026-12-22 we compared 20,000 generated expressions with Style Spec JS
27.6.0. Five exceeded the color tolerance. All five involved HCL interpolation
at zoom 5.5 and rounded to identical 8-bit RGBA values. The run found no new
semantic discrepancy in this sample. A separate predicate check illustrates
how both engines can agree on a surprising result.

## Reproduce from a source checkout

The [example](../../../examples/expression_replay/main.rs) uses the existing
Rust dev dependencies and a single Node process per comparison. Set
`ML_STYLE_SPEC` to an installed `@maplibre/maplibre-gl-style-spec` directory
containing `package.json` and `dist/index.mjs`. The runner checks the name and
version against [the repository pin](../../../reference/style-spec.json).

```sh
export ML_STYLE_SPEC="$PWD/node_modules/@maplibre/maplibre-gl-style-spec"
cargo test --locked -p ml-style-vm --example expression_replay -- --include-ignored
cargo build --locked -p ml-style-vm --example expression_replay
run=target/debug/examples/expression_replay
data=docs/measurements/expression-replay

"$run" --generate 20000 --seed 20261222 --compare > differences.jsonl
"$run" --compare < differences.jsonl
"$run" --compare < "$data/hcl.jsonl"
"$run" --compare < "$data/controls.jsonl"
"$run" --compare < "$data/search-progress.jsonl"
```

Comparisons print only reduced failures to stdout and counts to stderr.
Exit 0 means no difference, 1 means failures were found, and 2 indicates an
input or setup error. The five comparison commands above returned 1 here.
Use `--generate COUNT --seed N` alone to save the original requests. Both
standalone evaluators accept requests and reports containing an `input`.
For six contexts and additional operators, add `--generator typed` or
`--generator basic` to `--generate`. See the
[extended measurements](../expression-differential.md) for seeds and controls.
Requests with a `mode` of `filter`, `function` or `function-convert` compare
legacy filters and stop functions. The [legacy replay](../legacy-replay/README.md)
describes these modes, their generators and their
[controls](legacy-controls.jsonl).

For a v8 document, supply `style`, `layer`, `paint` and `cases` in place of
an expression request. The [style migration replay](../style-replay/README.md)
checks validation, compilation and migration in both engines. It also
checks whether migration changes the filter or paint in either engine.

```sh
"$run" < "$data/controls.jsonl"
node examples/expression_replay/oracle.mjs "$ML_STYLE_SPEC" < "$data/controls.jsonl"
```

## Separating known differences

The [typed property tests](../expression-diff-oracle.md) and the replay
driver share one Node adapter, Rust value tags, comparison logic and
[classifier](../../../examples/expression_replay/known.rs). The driver still
reports the first difference per request by default. Add `--new-only` to
report and fail on unclassified differences. When an earlier case has a
known difference, the runner checks subsequent cases in the same request.

```sh
"$run" --compare --new-only < "$data/edge-cases.jsonl"
```

### Known causes

[`known.rs`](../../../examples/expression_replay/known.rs) labels a reduced
report with `known` only after confirming the cause. For `match-label`, the JS
error path must point at a `match` label named like an `Object.prototype`
member. For `inherited-property` and `rgba-array`, replacing only the
suspected lookup key or array conversion must leave the Rust result
unchanged and make both engines agree. `projection-null` covers a JS
`TypeError` for a null `projectionDefinition` property. The mere presence of
an operator or name is not enough. The stderr summary counts each cause, and
`--compare --new-only` prints and fails only on unlabelled reports. When the
first differing case has a known cause, `--new-only` checks the later cases
of the same request too. Boolean assertions always remain visible.

On macOS arm64 with Node 26.13.0 and Style Spec JS 27.6.0, the six controls
produced two inherited lookups, one rejected label, one color difference and
two unclassified results involving `tan`. The last two depend on host math
libraries. With just the first four inputs, `--compare --new-only` exited 0.

With Style Spec 27.6.0 at `5d51f7b`:

| Generator | Seed | Differences | match-label | inherited-property | rgba-array | New |
|---|---:|---:|---:|---:|---:|---:|
| typed | 3 | 1,478 | 1,160 | 235 | 0 | 83 |
| basic | 2 | 76 | 7 | 68 | 1 | 0 |

The new reports are rounding differences: near-zero channels after HCL
interpolation, numbers printed by `concat`, and one-ULP `tan` differences
amplified by later operations (see the
[extended measurements](../expression-differential.md#results)).

```sh
"$run" --generate 20000 --generator typed --seed 3 --compare --new-only > new.jsonl
```

## What the comparison measures

One JSON line describes a standalone expression compiled once per engine,
then evaluated for each case. The only required fields are `expression` and
a nonempty `cases` array. Default inputs are zoom 0, an empty point feature,
empty feature state and no available images. Feature types use MVT codes 1–3.

```json
{"expression":["+",["number",["get","n"]],["number",["global-state","k"]]],"spec":{"type":"number"},"globalState":{"k":2},"cases":[{"zoom":5.5,"feature":{"type":2,"id":"way","properties":{"n":3}},"featureState":{"hover":true},"availableImages":["pin"]}]}
```

- The [Rust adapter](../../../examples/expression_replay/wire.rs) calls
  `compile_expression` and `try_evaluate`. The [JS adapter](../../../examples/expression_replay/oracle.mjs)
  calls `createExpression` and `evaluateWithoutErrorHandling`. Neither applies
  the property's fallback to evaluation errors.
- Results distinguish `null`, `undefined`, signed zero, infinities, NaN and
  typed values. Context values can use the single-key object
  `{"__special":"nan"}` or the tags `inf`, `-inf` and `-0`. Expression
  literals retain normal JSON syntax. Color reports include premultiplied
  channels and straight sRGB, including the RGB of transparent colors where
  available. Private unclipped color data and collator outputs are outside
  this protocol.
- The [comparator](../../../examples/expression_replay/diff.rs) allows 4 ULPs
  for finite nonzero numbers of the same sign and 64 for color channels.
  Zero and strings must match exactly, including digits inside strings.
  It counts mutual parse rejections separately.
  Two runtime errors agree regardless of wording. A JS exception is distinct
  from a runtime error. Invalid responses abort the comparison.
- Each failing request produces one report for the first differing case.
  `request` is one-based and `case` indexes the reduced input from zero.
  Reduction tries one case, removes unused context, and substitutes
  subexpressions while keeping the property spec and failure signature.
  The signature retains both values or error messages while ignoring paths
  and case positions. The 128-attempt limit bounds work per failure.
  The result can still contain redundant inputs.

## Results

Base `51da3e4` on macOS arm64, rustc 1.100.1 and Node 26.13.0. The
[generator](../../../examples/expression_replay/generate.rs) cycles through
number, string, boolean and color expressions. Each sees four contexts at
zooms 0, 5.5, 10 and 14.5 with different feature, state and missing values.
This covers standalone expression evaluation. Full style validation,
renderer integration and Native require separate comparisons.

| Seed | Requests | Cases | Matched requests | Both rejected | Differing requests |
|---:|---:|---:|---:|---:|---:|
| 42 | 1,000 | 4,000 | 1,000 | 0 | 0 |
| 20261222 | 20,000 | 80,000 | 19,995 | 0 | 5 |

The five [reduced inputs](hcl.jsonl) replayed with identical tagged results.
Each has an outer `interpolate-hcl`. The table shows the largest differences
across the four premultiplied channels. The ULP count can be large near zero.
For request 9288, the green channel was about 0.000000754. Clamping to [0, 1],
multiplying by 255 and rounding to the nearest integer gave the same value
in both engines for every channel, also when checked in straight sRGB.
The 8-bit check is diagnostic and does not suppress failures.

| Request | Reduction attempts | Max absolute difference | Max ULPs | Same premultiplied RGBA8 |
|---:|---:|---:|---:|:---:|
| 1556 | 35 | 1.076e-15 | 10,160,702 | yes |
| 5704 | 23 | 5.412e-16 | 78 | yes |
| 6224 | 29 | 2.420e-16 | 558 | yes |
| 9288 | 35 | 1.401e-15 | 13,234,314 | yes |
| 17336 | 26 | 6.245e-16 | 90 | yes |

The table above uses the debug profile. On `d30f430`, running the same
20,000 requests with `cargo build --locked --release -p ml-style-vm --example expression_replay`
and `target/release/examples/expression_replay` produced 71 differences.
The generated JSONL was byte-identical across profiles. All 71 involved HCL
and agreed after rounding premultiplied RGBA to 8 bits. The largest absolute
channel difference was 1.402e-15 or less.

The independent [positive controls](controls.jsonl) all reproduced after
reduction. They are excluded from the generated sample.

| Known input | Rust | JS | Report |
|---|---|---|---|
| `to-rgba` after `to-color` of `[64,32,16,0.5]` | `[64,32,16,0.5]` | `[128,64,32,0.5]` | `value` |
| `match` label `constructor` | Compiles | Duplicate label error | `parse` |
| Coerce a null property to `projectionDefinition` | Runtime error | `TypeError` | `exception` |

## When both engines agree

The tests check independently in each engine that `case(has("b"), e, e)`
preserves the result of `e` across 128 generated expressions and four
contexts. Both passed. To check another boolean predicate, set
`"assertTrue":true` on the request. A shared false result yields `property`.
Failure to produce a boolean yields `property_error` when both engines agree.
Ordinary engine differences still take precedence. The reducer keeps the
predicate intact and shrinks only its inputs.

The [search probe](search-progress.jsonl) asks whether searching again from
one past the first `a` moves off that match. It succeeds for `xaa` and fails
for `😀aa` in both engines. In the latter string, the first match is at
character index 1. Passing 2 as the next start offset selects the same
character because the emoji takes two UTF-16 code units. The returned index
is 1 again. This mixed convention is already covered by
[`tests/sequence_ops.rs`](../../../tests/sequence_ops.rs). The example
records a compatibility question without changing evaluation semantics.
