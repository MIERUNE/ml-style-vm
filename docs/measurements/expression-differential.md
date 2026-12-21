# Generated expression differential against Style Spec JS (2026-12-22)

`tests/expression_differential.rs` generates typed expressions with proptest and compares
ml-style-vm with `@maplibre/maplibre-gl-style-spec` through one long-running Node process
(`scripts/expression-oracle.mjs`, one JSON request and response per line). Each case compares
whether the expression compiles and, if both compile, the raw result (value, `null` or runtime
error) at zooms 0 and 5.5 for three features, with global state `{"g": 3, "gs": "x", "gn": null,
"gc": "rgba(0,0,255,0.25)"}` and feature state `{"fs": 2.5, "hover": true, "label": "Ä"}`.
Numbers agree within 4 ULPs (64 for color channels) or 1e-12 absolute. Strings agree when they
differ only in numbers that agree, because `concat` and `to-string` print numbers. A disagreement is shrunk with proptest's
`ValueTree` while the same kind of difference persists, then matched against known causes.

Two generators are available. The typed generator (default) builds number, string, boolean and
color subexpressions separately and combines them by result type: arithmetic and math,
`interpolate` / `-hcl` / `-lab` with linear, exponential and cubic-bezier curves, `step`, `case`,
`coalesce`, `match`, `let` / `var`, `in`, `index-of`, `slice`, `at`, conversions, `rgb` / `rgba`,
`feature-state` and `global-state`, nested three levels and optionally wrapped in a zoom curve.
The basic generator (`EXPR_GEN=basic`) is untyped. It targets the topics where divergences were expected: `to-color` with
translucent colors, `match` with unusual string labels, and conversions involving `null`.
Leaves include strings such as `"__proto__"`, `"-0"`, `"1e3"`, `"#ff000080"`, numbers such as
`-0`, `1e21` and 2^53 + 1, and `get` of present, `null` and missing properties.

## Results

Style Spec 27.6.0. Typed generator, 20,000 cases per seed (each shrink is capped at 400 oracle
calls):

| seed | both compiled | both rejected | groups after shrinking |
|---:|---:|---:|---|
| 3 | 16,382 (82%) | 2,458 | 2 known causes, `tan` precision |
| 4 | 16,515 (83%) | 2,332 | 2 known causes |
| 5 | 16,469 (82%) | 2,389 | 2 known causes, `tan` precision |

Seeds 1 and 2 with 10,000 cases gave the same causes. Before the comparator accepted near-zero
and in-text differences, the typed runs also reported color channels such as the green of red
after an HCL round trip (7.468544266833e-7 vs 7.468544266875e-7, 1e-17 apart) and `concat` output
with a 1-ULP `tan` difference.

Basic generator, 50,000 cases per seed:

| seed | both compiled | both rejected | groups after shrinking |
|---:|---:|---:|---|
| 2 | 8,022 | 41,971 | 3 known causes |
| 3 | 7,919 | 42,071 | 3 known causes |
| 4 | 7,861 | 42,130 | 3 known causes |

All disagreements reduce to three causes in Style Spec JS and one precision difference:

| cause | minimal case | Style Spec JS | ml-style-vm |
|---|---|---|---|
| `get` / `has` follow the prototype chain (`ctx.properties()[key]`) | `["get", "__proto__"]` | `{}`; `["has", "__proto__"]` is `true`; `["get", "constructor"]` is a function | `null`, `false` |
| `match` checks labels on a plain object (`typeof cases[String(label)] !== "undefined"`) | `["match", ["get", "s"], "__proto__", 1, 2]` | "Branch labels must be unique." (also `constructor`, `toString`) | compiles |
| `to-color` of an `[r, g, b, a]` array does not premultiply | `["to-rgba", ["to-color", ["to-rgba", ["to-color", "#ff000080"]]]]` | red 508.0 | red 255 |

The `libm` crate's `tan` (musl's kernel) differs from V8's fdlibm port by 1 ULP at some inputs,
and V8 is the correctly rounded one where checked: `tan(1)` is 1.5574077246549023 in V8 and
1.557407724654902 in ml-style-vm (exact 1.55740772465490223…); `tan(1.5)` is 14.101419947171719 vs
14.10141994717172 (exact 14.10141994717171938…). It is visible only when amplified
(`["tan", ["tan", 1.5]]`, `["sin", ["*", 1e21, ["tan", x]]]`) or printed with `concat`. The
grouping treats any shrunk case containing `tan` as this cause, so a different `tan` bug would be
hidden behind it.

The `to-color` cause was already recorded in docs/issues/conformance-and-soundness.md. No existing upstream
issue was found for the first two (searched maplibre/maplibre-style-spec for `__proto__`,
`prototype` and the error message). The legacy filter operators read `ctx.properties()[k]` too.

About 16% of basic cases compile on both sides; the rest exercise rejection paths. The typed
generator raises this to about 82% and found no new semantic divergence beyond the known causes.
It does not generate `to-color` of arrays, so the third cause appears only in basic runs.

## Reproduce

```sh
ML_STYLE_SPEC=/path/to/node_modules/@maplibre/maplibre-gl-style-spec EXPR_CASES=20000 EXPR_SEED=3 \
  cargo test --release --test expression_differential -- --ignored --nocapture
# untyped generator
ML_STYLE_SPEC=... EXPR_GEN=basic EXPR_CASES=50000 EXPR_SEED=2 cargo test ...
```

A basic run of 50,000 cases takes a few seconds. A typed run of 20,000 cases makes about 550,000
oracle calls, mostly while shrinking, and took a few minutes on a loaded machine.
