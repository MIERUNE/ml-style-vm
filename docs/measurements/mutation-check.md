# Seeded mutations

Each mutant in [mutation-check/mutants.py](mutation-check/mutants.py)
replaces one line with a plausible bug. A layer detects a mutant when it
fails with the change and passes without it. The control (no change) passed
every layer.

Measured 2026-12-22 on macOS arm64, Rust 1.100.1, LLVM 23 and Node 26.13.0.
The base was 798f224. The JS checks used Style Spec 27.6.0 and the GL JS
styles at 09dcd1c. The fuzzers started from the checked-in seeds with an empty
corpus and used the CI run counts: 50,000 for expressions and 10,000 for
styles and archives.

| Mutant | Unit and integration tests | GL JS corpus | Expression fuzz | Style fuzz |
| --- | :---: | :---: | :---: | :---: |
| S1 `round` keeps the sign through `js_round(value)` | ✓ | | | |
| S2 `min(0, -0)` takes the sign of the wrong operand | ✓ | | | |
| S3 exponential interpolation drops `- 1` from the denominator | ✓ | ✓ | | |
| S4 `match` stops normalizing −0 | ✓ | | ✓ | |
| S5 `to-number` stops trimming whitespace | ✓ | | | |
| S6 `downcase` maps ASCII only | | | | |
| T1 tree `%` uses `rem_euclid` | | | | |
| V1 VM `%` uses `rem_euclid` | | | | |
| V2 VM `min` uses `f64::min` | ✓ | | | |
| V3 VM interpolation reorders the multiply | ✓ | ✓ | ✓ | ✓ |
| P1 `geometry-type` reports a property dependency | ✓ | | | ✓ |
| A1 archive decoding skips the element count check | | | | |

The unit and integration column ran `cargo test --all-features --lib --tests`
without `ML_STYLE_SPEC`. The corpus column ran `upstream_corpus` with the JS
oracle. Its V3 detection came from the `internal-verify-vm` assertion that
compares the VM with the tree evaluator, not from the JS comparison. The
archive fuzzer detected none of the mutants. A1 is effectively equivalent:
callers cap capacity at 4,096 and every read is bounds checked.

Across the GL JS styles, the parsed layers contained no `round`, `min`,
`max` or `downcase`. They contained 3 `%`, 2 `to-number`, 16 `match`,
75 `interpolate`, 38 `step` and 29 `coalesce`.

## Missed mutants

The fuzzers detect S6, T1 and V1 with a larger budget. Each detection is the
VM and tree evaluator disagreeing (`src/compiler/mod.rs`). The run used one
seed and 10 times the CI count.

| Mutant | Expression fuzz, 500,000 runs | Style fuzz, 100,000 runs |
| --- | ---: | ---: |
| S6 | 144,977 | not detected |
| T1 | 313,764 | 41,731 |
| V1 | 124,547 | not detected |

`expression_properties` with `ML_STYLE_SPEC` detects S6 (1 failure) and
T1 (8 failures), but not V1. At the time it ran only in the nightly
[Upstream Oracle](../../.github/workflows/upstream-oracle.yml) workflow. The
`internal-testing internal-verify-vm archive` test job in CI now runs it on
every pull request. It took 1 s, and `matcher_properties` 15 s, in a local
debug build.

[js_numbers.rs](../../tests/js_numbers.rs) and [js_strings.rs](../../tests/js_strings.rs)
now hold JS reference values for `%` and for `downcase` and `upcase` beyond
ASCII. Both check the compiled expression. With `internal-testing` they also
check the tree evaluator. Each of S6, T1 and V1 fails these tests, T1 only
with `internal-testing`. CI runs that feature in its test matrix.

At 50,000 runs, S4 was detected with 1 of 5 seeds, at 34,586 runs. Typed
and mixed mutations detected V3 and P1 with every seed.

## Reproduce

Apply one mutant from the repository root, run the layers, then restore it.

```sh
f=$(python3 docs/measurements/mutation-check/mutants.py V1-vm-rem)
cargo test --locked --all-features --lib --tests
ML_STYLE_SPEC=/path/to/node_modules/@maplibre/maplibre-gl-style-spec \
  cargo test --locked --release --all-features --test expression_properties
node scripts/fuzz.ts -runs=50000 -seed=1
FUZZ_TARGET=style node scripts/fuzz.ts -runs=10000 -seed=1
git checkout -- "$f"
```

Remove `target/fuzz/corpus` and `target/fuzz/style/corpus` before each fuzz
run. For the GL JS corpus, set `ML_GL_JS_STYLES` and run `upstream_corpus` as
in [strict-corpus-oracle.md](strict-corpus-oracle.md). The fuzzers also need
`LIBFUZZER` as described in [development](../development.md).
