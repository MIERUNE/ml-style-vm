---
type: Measurement
title: "Stricter GL JS corpus differential (2026-12-22)"
status: stable
---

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
  `evaluateWithoutErrorHandling`, ml-style-vm uses `PropertyValue::try_evaluate`. Each sample is a value,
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

## Layout groups, property scans and symbols

Measured on 2026-12-22 at base `9083de4` with Rust 1.100.1 and Node 26.13.0.
The [corpus test](../../tests/upstream_corpus.rs) compares each live style
and its archive-restored copy to the same JS expectations. Counts below
describe the inputs once, across 2,017 GL JS render and query styles.

| Comparison | Samples | Unexpected differences |
| --- | ---: | ---: |
| Ordered layer IDs from Style Spec JS `groupByLayout(derefLayers(...))` | 3,850 groups | 0 |
| `PropertyScan` against Style Spec JS property evaluation | 348,236 values | 0 |
| Symbol strings after GL JS `resolveTokens` | 40,264 strings | 0 |

The group comparison uses `layout_zoom_group_index` and preserves group
and member order. A scan combines the layer's requested layout and paint
properties. It uses the same state, images and canonical tile as scalar
evaluation and stays alive across four features per zoom. The 12,437
declarations run at seven zooms with the existing ULP limits. The existing
validation allowlist accounts for six differences. JS alone rejected five
styles and Rust alone rejected one. Both color entries with rounding
differences stayed within the existing tolerance.

For `text-field` and `icon-image`, the JS adapter follows the eligibility rule
in [SymbolStyleLayer](https://github.com/maplibre/maplibre-gl-js/blob/09dcd1c147916f91a2c83849f4e41623a99df579/src/style/style_layer/symbol_style_layer.ts).
It calls the pinned [GL JS helper](https://github.com/maplibre/maplibre-gl-js/blob/09dcd1c147916f91a2c83849f4e41623a99df579/src/util/resolve_tokens.ts)
on constant and camera strings outside expression syntax. Rust independently
checks eligibility and expands the scan output. Of the 40,264 strings,
4,024 changed after substitution. This covers template expansion before
shaping. It does not run the renderer, place symbols or compare pixels.

### Run the comparison

Use the Style Spec JS package from the setup above. Set `GL_JS` to a checkout
of `maplibre/maplibre-gl-js` at `09dcd1c147916f91a2c83849f4e41623a99df579`.
The [scheduled workflow](../../.github/workflows/upstream-oracle.yml) uses
a sparse checkout with the render and query `style.json` files plus
`src/util/resolve_tokens.ts`. For a separate directory of extracted styles,
set `ML_GL_JS_STYLES` to the directory containing `render/` and `query/`.

```sh
export ML_STYLE_SPEC="$O/spec/node_modules/@maplibre/maplibre-gl-style-spec"
export ML_GL_JS_ROOT="$GL_JS"
export ML_GL_JS_STYLES="$GL_JS/test/integration"
export ML_GL_JS_STYLES_MIN=1900
node scripts/corpus-oracle.mjs "$ML_STYLE_SPEC" --symbol-fixture | diff -u tests/compatibility/symbol-scan.json -
cargo test --locked --release --all-features --test upstream_corpus -- --nocapture
```

The small [offline fixture](../../tests/compatibility/symbol-scan.json)
combines a label template, a literal expression containing braces and
state-dependent opacity. Run `cargo test --locked --test upstream_corpus symbol_scan`
without Node or the external corpus. In separate temporary copies, reversing
the group, changing a resolved label, marking the icon eligible, and changing
the third opacity each failed at the corresponding assertion.
