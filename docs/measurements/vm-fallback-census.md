---
type: Measurement
title: "Real-style VM fallback census (`ml-style explain`)"
status: stable
---

# Real-style VM fallback census (`ml-style explain`)

Measured on 2026-12-20 against `ml-style-vm` commit `01e6564` using the existing
`ml-style explain` CLI (`cli/src/main.rs`) with zero source changes.

The census classifies every filter, paint, and layout expression in real styles
by static `Expression::explain()` (`Constant`, `Compiled`, `Interpreted`) and
separates interpreted expressions into:

- **Feature-dependent** (evaluated per feature at tile/bucket build time),
- **Feature-constant** (zoom-only or global-state-only; evaluated once per
  layer/zoom), and
- **Legacy functions** (pre-expression `{ "stops": [...] }` objects).

## Summary across styles

| Style (SHA-256 prefix) | Layers | Filters (C / VM / I) | Paint (C / VM / I) | Layout (C / VM / I) | Feature-dep `I` | Camera/global `I` | Legacy `I` |
|---|---:|---:|---:|---:|---:|---:|---:|
| `americana-full` (`203b50261931`) | 342 | 0 / 338 / **0** | 400 / 651 / 276 | 912 / 206 / **0** | **64** | 195 | 17 |
| `americana-bench` (`5d465d340be4`) | 343 | 0 / 338 / **0** | 402 / 651 / 277 | 913 / 206 / **0** | **64** | 196 | 17 |
| `liberty-full` (`4382b16564bf`) | 84 | 0 / 82 / **0** | 112 / 0 / 74 | 59 / 0 / **0** | **0** | 74 | 0 |
| `bright-full` (`bd22d8fcf7ce`) | 99 | 0 / 92 / **0** | 197 / 0 / 67 | 208 / 0 / 18 | **0** | 0 | 85 |
| `bright-full` **after `ml-style migrate`** | 99 | 0 / 52 / **40** | 197 / 0 / 67 | 176 / 25 / 25 | **47** (40 filter + 7 `icon-image`) | 85 | 0 |
| `weather-app` (`faa9e8798141`, 42 symbol) | 182 | 2 / 158 / **3** | 93 / 171 / 187 | 250 / 30 / 129 | **41** (3 filter + 16 paint + 22 layout) | 278 | 0 |

(`C` = Constant, `VM` = Compiled, `I` = Interpreted.)

## Key findings

### 1. `ml-style migrate` regresses 40 / 92 OSM Bright filters (43%) from `Compiled` to `Interpreted`

- **Observed**: Before migration, all 92 legacy filters in `bright-full` compile
  to VM bytecode (0 interpreted). After `ml-style migrate`, **40 filters**
  (`waterway_stream_canal`, `tunnel_*`, etc.) fall back to `Interpreted` and
  lose `FilterBatch` eligibility.
- **Root cause**:
  - `src/style/migrate.rs:223-232` rewrites every legacy `["in", key, ...]` and
    `["!in", key, ...]` filter into:
    ```json
    ["case",
      ["in", ["typeof", ["get", "class"]], ["literal", ["string", "number", "boolean"]]],
      ["in", ["get", "class"], ["literal", ["stream", "canal"]]],
      false]
    ```
    The `typeof` guard is intentionally required so non-scalar property values
    (arrays/objects) return `false` instead of throwing an evaluation error
    inside `!in` or `any`.
  - However, `src/compiler/lower/comparison.rs:75-88` only lowers `typeof(get)`
    in `Comparison` (`==` / `!=`), whereas `Node::In` lowering only checks
    `get(needle)` and does not recognize `type_of(needle)`.
- **Resolution (implemented 2026-12-20)**: Added `Lowering::typeof_in`
  (`src/compiler/lower/comparison.rs`, `src/compiler/lower.rs`) for fixed
  literal arrays of primitive type names (`"null"`, `"number"`, `"boolean"`,
  `"string"`), conservatively falling back for non-primitive names sharing
  `OTHER`. Re-running `ml-style migrate bright.json | ml-style explain -`
  confirmed **92 / 92 filters (`100%`) `Compiled`, `0 Interpreted`**.

### 2. Multi-arm `select_match` expansion causes 64 Americana composite `line-width` expressions to miss base compilation and duplicate bytecode

- **Observed**: All 64 feature-dependent `Interpreted` expressions in
  `americana.json` are 3-stop composite `paint["line-width"]` expressions
  (`rail_dashes_tunnel_*`, `inputs: ["properties", "zoom"]`, 142 JSON tokens
  each). Every stop is a 2-arm `match` on `subclass` (`["rail", "preserved",
  "narrow_gauge", "subway"]` → nested `match(service)`, `"monorail"` → nested
  `match(service)`, fallback → nested `match(service)`).
- **Root cause**:
  - In `src/compiler/lower/selection.rs:76-95`, the deduplication guard
    `if let [yes] = outputs` only applies to **single-arm** matches. For 2+
    arms, lines 92–95 emit `outputs[j]` once per label and `fallback` twice:
    the 4-label arm is duplicated 4× and `fallback` 2× (**7 copies of inner
    `match(service)` per stop instead of 3**).
  - Unspecialized `Node::Interpolate` lowering (`src/compiler/lower/curve.rs:48-64`)
    references each stop twice across adjacent intervals/clamps, expanding the
    3-stop tree past `MAX_OPS = 1024`, so `Expression::compile` leaves
    `self.compiled = None`.
- **Runtime vs `explain()` nuance**:
  - At runtime, `PropertyPlan` / `Scan` calls `expr.prepare_zoom(zoom)`
    (`src/style/batch.rs:232`, `src/scan.rs:97`), which invokes
    `ZoomPrograms::prepare` (`src/compiler/zoom.rs:47`) and lowers only the 2
    adjacent stops (`Program::interval`). That fits under `MAX_OPS = 1024`, so
    these 64 expressions **do run on the VM at runtime**—meaning
    `Expression::explain()` reports a false negative for zoom-specialized
    composite expressions.
  - **Resolution (implemented 2026-12-20)**: Generalized `select_match`
    (`src/compiler/lower/selection.rs`) to group labels per arm whenever any
    non-constant arm has multiple labels or the fallback is non-constant.
    Re-running `ml-style explain americana.json` confirmed `paint` compiled
    increased from **`651 → 715` (+64)** with **`0` feature-dependent
    non-legacy `Interpreted` expressions** across all 343 layers.

### 3. Pure camera (`zoom`-only) expressions dominate raw `Interpreted` counts

- `Program::finish` (`src/compiler/mod.rs:225`) intentionally skips compilation
  when `inputs.camera_only()` is true because camera-only expressions evaluate
  once per layer per zoom, not per feature.
- In raw `ml-style explain` output, these account for **195–196 / 276**
  interpreted paint expressions in Americana, **74 / 74** in Liberty, and
  **85 / 132** in migrated Bright. Separating camera-only expressions from
  per-feature fallbacks in `ExpressionInfo` or CLI summaries avoids
  misattributing them as VM coverage gaps.

### 4. Remaining per-feature fallbacks on symbol/theme-heavy styles (`weather-app`)

Across the 41 feature-dependent `Interpreted` expressions in `weather-app`
(182 layers including 42 symbol layers):

- **14× `layout["text-field"]` (`formatted`)**: `coalesce`/`get` and
  `step(zoom, match(..., coalesce(get(...))))` (addressed in PRs #66/#80; see
  [let-split-text-field.md](let-split-text-field.md)).
- **12× `paint["line-color"]` (`color`)** and **4× `paint["fill-color"]`**:
  `let` + `to-rgba` + `rgba` or `global-state` nested inside `interpolate`
  color arms.
- **7× `layout["icon-image"]` (`resolvedImage`)**: `image(concat(..., global-state))`
  and nested `match` over dynamic image names.
- **3× `filter`**: complex nested `case` / `step` / `match` chains with `has` +
  `get`.
- **1× `layout["text-size"]` (`number`)**: composite `interpolate` whose inner
  `match` uses a dynamic `case` input expression (`match(case(...), ...)`).

## Reproduction

```sh
cargo build --offline --release -p ml-style

# Inspect any style directly
./target/release/ml-style explain path/to/style.json

# Compare OSM Bright before and after migration
./target/release/ml-style explain path/to/bright.json
./target/release/ml-style migrate path/to/bright.json | ./target/release/ml-style explain -
```

Fixture SHA-256 digests used above:

```text
203b502619310fd5...  americana-full   (1,171,174 B, 342 layers)
5d465d340be4eee1...  americana-bench  (1,042,965 B, 343 layers)
4382b16564bf7d6e...  liberty-full     (   30,884 B,  84 layers)
bd22d8fcf7ce007c...  bright-full      (   30,339 B,  99 layers)
faa9e8798141df3f...  weather-app      (  564,020 B, 182 layers)
```
