# Stricter GL JS corpus differential (2026-12-22)

`tests/upstream_corpus.rs` compares ml-style-vm with `@maplibre/maplibre-gl-style-spec` on the
MapLibre GL JS render and query `style.json` fixtures. This note records what changed when the
comparison was made stricter, and how to reproduce it.

## What was loosened before

- A property name unknown to ml-style-vm returned the oracle's own results, so it counted as a match.
- Numbers matched within a relative error of 1e-6: 1000000 and 1000001 were equal.
- Both sides substituted the property default for `null`, `undefined` and runtime errors, so only
  the defaulted value was compared.
- JSON serialization dropped the sign of zero.

## Changes

- Unknown property names are counted and fail the test.
- Agreement is graded: exact, within 4 ULPs (64 for color channels), within 1e-6, or mismatch.
  Anything looser than the ULP bound fails. The counts per grade are printed.
- Properties are also compared before default substitution: the oracle uses
  `evaluateWithoutErrorHandling`, ml-style-vm uses `PropValue::try_evaluate`. Each sample is a value,
  `null`, or `{"__error": true}`.
- `-0` is serialized as `"-0"` on both sides.
- Inputs: a fourth feature with edge values (a `null` property, `-0`, numeric and boolean strings,
  a translucent color string, `1e21`, and an id beyond 2^53), and zooms 2.5, 13.75 and 22 in
  addition to 0, 5, 10 and 14.

## Results

Style Spec 27.6.0, GL JS fixtures at 09dcd1c (2,017 styles, 13,280 entries):

| | before | after |
|---|---:|---:|
| evaluations | 159,360 | 371,840 |
| defaulted results exact | 13,280 | 13,278 |
| raw results compared | — | 12,437 (12,435 exact) |
| raw samples that are runtime errors / `null` | — | 1,075 / 189 (4 zooms, 3 features) |
| not compared | hidden | 0 |
| mismatches | 0 | 0 |

The two inexact entries are color interpolation at fractional zooms. In
`render/tests/background-color/colorSpace-oklch` at zoom 2.5, the green channel differs by 16 ULPs
(0.12589734710485467 vs 0.12589734710485423). Style Spec JS converts with rounded decimal matrices;
ml-style-vm uses the rational CSS Color 4 matrices. The difference is far below one 8-bit step.

Mutation check: returning `null` instead of an error from `try_evaluate` on the Rust side makes 99
raw comparisons fail, while the defaulted comparison still passes.

## Reproduce

```sh
O=/tmp/mlvm-oracle
npm install --prefix $O/spec --ignore-scripts --no-save --package-lock=false \
  "@maplibre/maplibre-gl-style-spec@$(node -p "require('./reference/style-spec.json').version")"
# Sparse-checkout test/integration/{render,query}/tests/**/style.json of maplibre-gl-js
# 09dcd1c147916f91a2c83849f4e41623a99df579 into $O/styles, as .github/workflows/upstream-oracle.yml does.
ML_GL_JS_STYLES=$O/styles \
ML_STYLE_SPEC=$O/spec/node_modules/@maplibre/maplibre-gl-style-spec \
  cargo test --locked --release --all-features --test upstream_corpus -- --nocapture
```
