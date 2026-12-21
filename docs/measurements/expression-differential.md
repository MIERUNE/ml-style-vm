# Generated expression differential against Style Spec JS (2026-12-22)

`tests/expression_differential.rs` generates typed expressions with proptest and compares
ml-style-vm with `@maplibre/maplibre-gl-style-spec` through one long-running Node process
(`scripts/expression-oracle.mjs`, one JSON request and response per line). Each case compares
whether the expression compiles and, if both compile, the raw result (value, `null` or runtime
error) at zooms 0 and 5.5 for three features. A disagreement is shrunk with proptest's
`ValueTree` while the same kind of difference persists, then matched against known causes.

The first generator targets the topics where divergences were expected: `to-color` with
translucent colors, `match` with unusual string labels, and conversions involving `null`.
Leaves include strings such as `"__proto__"`, `"-0"`, `"1e3"`, `"#ff000080"`, numbers such as
`-0`, `1e21` and 2^53 + 1, and `get` of present, `null` and missing properties.

## Results

Style Spec 27.6.0, 50,000 cases per seed:

| seed | both compiled | both rejected | groups after shrinking |
|---:|---:|---:|---|
| 2 | 8,022 | 41,971 | 3 known causes |
| 3 | 7,919 | 42,071 | 3 known causes |
| 4 | 7,861 | 42,130 | 3 known causes |

All disagreements reduce to three causes in Style Spec JS:

| cause | minimal case | Style Spec JS | ml-style-vm |
|---|---|---|---|
| `get` / `has` follow the prototype chain (`ctx.properties()[key]`) | `["get", "__proto__"]` | `{}`; `["has", "__proto__"]` is `true`; `["get", "constructor"]` is a function | `null`, `false` |
| `match` checks labels on a plain object (`typeof cases[String(label)] !== "undefined"`) | `["match", ["get", "s"], "__proto__", 1, 2]` | "Branch labels must be unique." (also `constructor`, `toString`) | compiles |
| `to-color` of an `[r, g, b, a]` array does not premultiply | `["to-rgba", ["to-color", ["to-rgba", ["to-color", "#ff000080"]]]]` | red 508.0 | red 255 |

The third was already recorded in docs/issues/conformance-and-soundness.md. No existing upstream
issue was found for the first two (searched maplibre/maplibre-style-spec for `__proto__`,
`prototype` and the error message). The legacy filter operators read `ctx.properties()[k]` too.

About 16% of generated cases compile on both sides; the rest exercise rejection paths. A
generator that tracks result types would reach deeper combinations.

## Reproduce

```sh
ML_STYLE_SPEC=/path/to/node_modules/@maplibre/maplibre-gl-style-spec EXPR_CASES=50000 EXPR_SEED=2 \
  cargo test --release --test expression_differential -- --ignored --nocapture
```

Each run of 50,000 cases takes a few seconds.
