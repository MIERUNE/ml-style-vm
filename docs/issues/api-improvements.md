# Renderer-facing API improvements

Status — proposed (audited against `origin/main` `2eeec0f` and `maplibre-gl-js` `09dcd1c14` / v6.23.0).

## 1. Expose `Color::display_p3(&self) -> [f64; 4]`

- **Location**: `src/color/mod.rs`, `src/color/spaces.rs`.
- **Motivation**: `Color` already preserves `Extra::Unclipped` channels for out-of-sRGB `display-p3`, `oklch`, and `oklab` colors. Adding `XYZ_TO_LINEAR_DISPLAY_P3` and `Color::display_p3()` gives wide-gamut renderers parity with `Color.prototype.displayP3` in `maplibre-style-spec` (`src/expression/types/color.ts:177`, `src/util/color_spaces.ts:275`).

## 2. ~~Support `GlobalState` overrides in `RootProperties` evaluation~~ (landed in PR #43)

Merged on `origin/main` in PR #43 (`9b2b75e` / `3603f60`). `RootProperties::evaluate(key, &env)` uses the environment's zoom and global state, including for ambient light fallbacks. The former zoom argument is replaced by `&Environment::at_zoom(zoom)` for document defaults. See [map-wide properties](../usage.md#evaluate-map-wide-properties) and `cargo test --test root_properties`.

Still open: whether to expose an explicit ambient declaration flag separately from `get`.

## 3. Expose `distance_from_camera` on `PropertyScan`

- **Location**: `src/style/batch.rs:289-330`.
- **Motivation**: `PropertyScan` exposes `heatmap_density`, `elevation`, `line_progress`, and `accumulated` for per-sample updates (`Dependencies::SAMPLE_INPUTS`), but omits `distance_from_camera`, forcing callers to recreate a scan per symbol depth.

## 4. Expose remaining parsed source and `$root` metadata

- **Location**: `src/source/tiled.rs:183-198`, `src/style/mod.rs:136-155`.
- **Implemented** — [`TileJson::sparse`](../usage.md) resolves the vector source flag for ancestor fallback after a 404.
- **Remaining work** — `TileJson` still omits `attribution` and `volatile`. Similarly, `Style` validates but does not expose `$root` camera/metadata fields (`center`, `centerAltitude`, `zoom`, `bearing`, `pitch`, `roll`, `transition`, `font-faces`, `name`, `metadata`), forcing hosts to re-read the raw JSON.
