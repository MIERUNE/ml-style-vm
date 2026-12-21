# Feature-state and global-state invalidation (P2)

Status — open. Investigation in progress, 2026-12-20, on `origin/main` `de3cd8d`.
Sections are added as they are verified. Each claim names how it was checked.

Complements the P2 row in
[renderer-cooperation-and-roadmap.md](renderer-cooperation-and-roadmap.md#renderer-api-priorities)
and the state rows of the [GL JS call-site audit](gl-js-api.md).

## Comparing state inputs

Use `Value::cache_eq` for individual state values and `GlobalState::cache_eq` for
overrides with unchanged defaults. Structural equality alone cannot justify
skipping evaluation. For example, `["==", ["global-state", "x"], ["global-state", "y"]]`
changes from true to false when two keys sharing one array receive separate
copies. Reproduce with `cargo test --lib cache_comparison_preserves_identity`.

## How GL JS 6.23.0 invalidates state

Checked in GL JS source `09dcd1c` and Style Spec 27.6.0 `dist/index.cjs`.

- **feature-state has no key granularity.** Each expression carries one
  boolean, `isStateDependent` (`!isStateConstant(expression)`). On
  `setFeatureState`, `Tile.setFeatureState` (`tile/tile.ts:529`) walks every
  bucket of the changed source-layer. `ProgramConfiguration.updatePaintArrays`
  (`data/program_configuration.ts:573`) looks up each changed ID in the
  sorted `FeaturePositionMap`, re-reads the feature with `vtLayer.feature(index)`
  and re-evaluates every state-dependent source, composite or cross-faded
  binder for each vertex range. Composite binders evaluate twice (z, z+1).
- **feature-state is paint-only.** The Style Spec rejects it in filters and
  layout. ml-style-vm matches: `src/style/validation.rs` reports
  "Layer filters cannot use feature-state" and "Layout properties cannot use
  feature-state". No geometry rebuild is ever needed for feature-state.
- **global-state is key-granular.** Every property expression stores
  `globalStateRefs = findGlobalStateRefs(expression)`. `Style._applyGlobalStateChanges`
  (`style/style.ts:411`) splits the refs per layer into layout-affecting
  (reload the whole source), paint-affecting (update that paint property only)
  and visibility-affecting (recalculate visibility).

Consequence: GL JS parity needs **global-state key sets**. Feature-state key
sets are an optimization beyond GL JS, useful for `ml2drender` hover paths
(skip layers whose state keys are disjoint from the changed keys).

## What ml-style-vm provides today

Checked in source and with a scratch example on `de3cd8d`.

- `Dependencies::FEATURE_STATE` and `Dependencies::GLOBAL_STATE` are single bits.
  There is no API that returns the referenced state keys. Nothing equivalent
  to `findGlobalStateRefs` exists.
- `PropertyKeys` (`src/property_keys.rs`) already solves the same problem for
  feature properties: `Known(BTreeSet<String>)` or `All` when a key is
  computed. Its visitor reads the literal first argument of the compound node
  that sets the dependency bit. A state-key analysis can reuse this shape.
- `["global-state", k]` parses to `Node::GlobalState(String)`, so its key is
  always a literal. `["feature-state", k]` accepts any string expression,
  so a computed key must map to an `All` variant.
- `PropertyScan::evaluate_with_state` and `LayerScan::evaluate_with_state`
  evaluate one feature with one state object. `LayerScan::evaluate_many`
  returns `LayerScanError::FeatureStateRequired` when the plan reads state.
  Stateful plans never reuse cached rows (`enable_row_reuse` requires
  dependencies within `FEATURE_PROPERTIES | ZOOM | GLOBAL_STATE`).
- **Every feature-state expression is interpreted.** `Expression::explain()`
  reports `ExecutionPath::Interpreted` for
  `["case", ["boolean", ["feature-state", "hover"], false], 1, 0.5]`, a color
  variant, `["number", ["feature-state", "v"], 0]` and a zoom curve with a
  state-dependent stop. The same `case` over `["global-state", "sel"]` and a
  `match` over `["get", "class"]` report `Compiled`. The typical hover
  highlight therefore takes the tree evaluator on every update.

## Global state key API

Implemented (`analysis::LayerGlobalStateKeys`, `Expression::global_state_keys`,
`PropValue::global_state_keys`, `Layer::global_state_keys`). See
[usage](../usage.md#select-updates-by-global-state-key). The host can cache
the result without changing the compiled expression or archive layout.
`Expression` and `PropValue` return a sorted set. `Layer` returns a separate
set for each of filter, layout, paint and visibility, or `None` when
uncompiled inputs make a complete answer impossible. The incremental
compiler shares the traversal and stops on the first changed default.

Feature-state key sets are also implemented (`Expression::feature_state_keys`,
`PropValue::feature_state_keys`, `Layer::feature_state_keys`), reusing
`analysis::PropertyKeys`. A computed key or uncompiled layer declaration returns
`PropertyKeys::All`, so it conservatively matches every changed feature-state
key. Host update scheduling and changed feature ID tracking are separate from
this analysis.

## Where state appears

Static scan of layer filters, layout and paint (script:
[`state-scan.mjs`](../measurements/state-scan.mjs), deduplicated by file SHA-256;
run `node docs/measurements/state-scan.mjs FILES...`).

| Corpus | Unique styles | With feature-state | feature-state refs | Computed keys | With global-state |
|---|---:|---:|---:|---:|---:|
| GL JS `test/integration/{render,query}/tests/**/style.json` | 1,987 | 24 refs in tests | 24 | 0 | 12 distinct keys |
| Local basemap snapshots under `/private/tmp/**/styles/*.json` (>20 kB) | 84 | 0 | 0 | 0 | 1 style, `text-field` |

- Every feature-state reference is a paint property with a literal key.
  `circle-color` dominates the tests; line width/offset/gap, circle radius,
  fill, fill-extrusion and icon colors also appear. Two of 24 also read zoom.
- Basemaps do not use feature-state. It comes from application overlays
  (hover and selection layers added at runtime). A P2 benchmark therefore
  needs a synthetic overlay on real tiles, not the existing basemap fixtures.
- global-state reaches layout (`text-field`, `visibility`, line limits) in
  the tests, so the layout/visibility split in the proposed API is exercised.

## Next steps

- [x] Count state references in the benchmark styles and MapLibre render tests.
- [x] Measure per-feature cost ([state-update.md](../measurements/state-update.md)).
      Feature-state paint runs 8–10× slower than the same logic compiled
      (about 245 vs 29 ns per feature for three properties). Single hover
      updates are negligible either way; initial bucket population and bulk
      state updates pay the interpreter for every feature.
- [x] Prototype compiling literal `feature-state` reads
      ([patch](../measurements/feature-state-compile.patch), about 20 lines;
      [results](../measurements/state-update.md#compiling-literal-feature-state-reads-prototype)).
      Verified against the tree evaluator (full suite under
      `internal-verify-vm` plus a 14,112-evaluation differential run).
      Stateful paint cost halves (≈245 → ≈118 ns per feature for three
      properties). No public API change. Archive round-trip test added to
      the patch; `styles.wasm` gzip does not grow.
- [x] Open the compile change as #57 (`perf/compile-feature-state`,
      `ARCHIVE_VERSION` 15). CI size script: gzip −4.5 KB, incidental
      inlining. Wasm: 1.5–3.2× faster per stateful expression
      ([details](../measurements/state-update.md#pr-branch-on-e81c855-ci-script)).
- [x] Prototype `feature_state_keys` / `global_state_keys` next to
      `property_keys` ([patch](../measurements/state-keys.patch), about 45 lines,
      on `de3cd8d`). Checked against the Style Spec on all 65 GL JS
      render/query test styles that mention `global-state` or `feature-state`:
      the same 59 entries (35 global-state on filters, layout and paint;
      24 feature-state on paint), no differences. Reproduce:

      ```sh
      git apply docs/measurements/state-keys.patch   # in a de3cd8d checkout
      cp docs/measurements/state-keys.rs examples/statekeys.rs
      G=path/to/maplibre-gl-js/test/integration
      files=$(find $G/render/tests $G/query/tests -name style.json | xargs grep -l -E '"(global|feature)-state"')
      cargo run --release --example statekeys -- $files | sort > vm.txt
      node docs/measurements/state-refs.mjs path/to/maplibre-gl-style-spec $files | sort > js.txt
      diff js.txt vm.txt
      ```

      Still to decide before a PR: the per-layer split (filter, layout,
      paint, visibility) and whether `Layer` exposes it directly. The patch
      only adds `Expression` and `PropValue` methods.

## After #57: what stays interpreted

Checked 2026-12-20 on #57 with the `paths` example and
[color-string-cost.rs](../measurements/color-string-cost.rs) (native, one
expression, `EvalContext` per call, 1 M calls).

- In the 24 GL JS test styles that use `feature-state`, every paint site
  that is still interpreted is a color built from a runtime string: 15 sites,
  all `["coalesce", ["feature-state", "color"], …]`, three with a
  `global-state` fallback. Number and boolean `coalesce` already compile.
- The same limit applies to properties. `["get", "color"]`, `to-color` and
  `coalesce` with color output run in the tree interpreter, because the VM
  has no runtime CSS color parse. This is the usual overlay pattern
  (`"fill-color": ["get", "color"]`).

  | Expression (color output) | Path | ns per call |
  |---|---|---:|
  | `["get", "color"]` | interpreted | 60.2 |
  | `["to-color", ["get", "color"]]` | interpreted | 60.8 |
  | `["coalesce", ["get", "color"], "black"]` | interpreted | 69.1 |
  | `["coalesce", ["feature-state", "color"], "black"]` | interpreted | 47.5 |
  | `["match", ["get", "c"], "a", "red", "blue"]` | compiled | 27.7 |
  | `["case", ["==", ["feature-state", "mode"], "on"], "red", "blue"]` | compiled | 27.4 |

  Per call this looks like a 2× gain, but scans tell a different story
  ([color-scan.rs](../measurements/color-scan.rs): `fill-color` plus a
  compiled `fill-opacity`, 4,096 features, 8 distinct color strings, two
  runs, ns per feature):

  | `fill-color` | MVT tags | Objects |
  |---|---:|---:|
  | `["get", "color"]` (interpreted) | 20.1–20.4 | 124.0–127.1 |
  | `["to-color", ["get", "color"]]` (interpreted) | 20.2 | 124.6 |
  | `["coalesce", ["get", "color"], "black"]` (interpreted) | 20.2–20.5 | 146.1–157.2 |
  | `match` on another key to the same literal colors (compiled) | 20.1–20.4 | 88.8–89.0 |

  With MVT tags the scan already memoizes per dictionary value, so the
  interpreted forms cost the same as compiled ones. With objects
  (GeoJSON in `ml2drender`) the gap is 35–68 ns per feature, and it is
  mostly the CSS parse itself (`Color::parse`: 11–13 ns for hex, 21–38 ns
  for names, 62–101 ns for `rgb()`/`hsl()`). Compiling the read without a
  parse cache would recover only the interpreter overhead (about 20 ns).
  Decision (2026-12-20): do not compile string colors. If GeoJSON overlays
  matter, a scan-local memo keyed by the property value for
  single-property expressions on object features would cover this and
  other interpreted reads such as `text-field`; not prototyped.
- False lead, for the record: `paths` reports 64 Americana rail
  `line-width` curves as interpreted. Three or more stops of nested `match`
  exceed `MAX_OPS` (the budget counts the tree, so stop values shared
  between segments count twice). Scans specialize composite curves per
  zoom to a two-stop interval, which compiles, so the renderer path is not
  affected. `paths` and `explain()` show the plan before specialization.
