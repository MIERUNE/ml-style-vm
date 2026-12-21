# Renderer-facing API improvements

Status — proposed (audited against `origin/main` `2eeec0f` and `maplibre-gl-js` `09dcd1c14` / v6.23.0).

## 1. ~~Expose `Color::display_p3(&self) -> [f64; 4]`~~ (implemented)

- **Location**: `src/color/mod.rs`, `src/color/spaces.rs`.
- **Resolution**: Added `XYZ_TO_LINEAR_DISPLAY_P3` (CSS Color 4 exact rational inverse) and `Color::display_p3(&self) -> [f64; 4]`, preserving wide-gamut `Extra::Unclipped` / `Extra::UnclippedOriginal` channels and clipping out-of-P3 channels per channel to `[0.0, 1.0]`. Covered by `cargo test --test css_color`.

## 2. ~~Support `GlobalState` overrides in `RootProperties` evaluation~~ (landed in PR #43)

Merged on `origin/main` in PR #43 (`9b2b75e` / `3603f60`). `RootProperties::evaluate(key, &env)` uses the environment's zoom and global state, including for ambient light fallbacks. The former zoom argument is replaced by `&Environment::at_zoom(zoom)` for document defaults. See [map-wide properties](../usage.md#evaluate-map-wide-properties) and `cargo test --test root_properties`.

Still open: whether to expose an explicit ambient declaration flag separately from `get`.

## 3. Expose `distance_from_camera` on `PropertyScan`

- **Location**: `src/style/batch.rs:289-330`.
- **Motivation**: `PropertyScan` exposes `heatmap_density`, `elevation`, `line_progress`, and `accumulated` for per-sample updates (`Dependencies::SAMPLE_INPUTS`), but omits `distance_from_camera`, forcing callers to recreate a scan per symbol depth.
- **Status**: Deferred until P0 settles `PropertyScan`'s public shape (avoiding premature public-field commitments before typed output APIs are finalized).

## 4. Expose remaining parsed source and `$root` metadata

- **Location**: `src/source/tiled.rs:183-198`, `src/style/mod.rs:136-155`.
- **Implemented** — [`TileJson::sparse`](../usage.md) resolves the vector source flag for ancestor fallback after a 404.
- **Implemented** — `TileJson::attribution` and `GeoJsonOptions::attribution` preserve raw attribution, including empty strings and markup.
- **Deferred** — Add `TiledSource::volatile` only when a renderer needs local cache control. It belongs to the style declaration and must be available before fetching TileJSON. GL JS 6.23.0 does not merge it in `load_tilejson.ts`.
- **Implemented** — `Style` and `StyleParts` expose `$root` metadata (`name`, `metadata`, `center`, `center_altitude`, `zoom`, `bearing`, `pitch`, `roll`, `transition: Option<Transition>`, and `font_faces: Vec<(String, Vec<FontFace>)>`), with full `archive` round-trip support (`ARCHIVE_VERSION = 15`) and unit/archive tests in `src/style/tests.rs` and `tests/archive.rs`.

## 5. Reduce renderer glue around evaluation inputs (partially implemented)

Surveyed against the ml2drender call sites (pinned at `5b34bf8`).

- **Implemented** — `Environment::with_bearing`, `with_pitch` and `context()` let a renderer build one `Environment` per frame and derive the `EvalContext` from it instead of setting the same camera, state and script inputs twice.
- **Implemented** — `RootProperties::from_style(&J)` compiles `projection`, `light`, `sky` and `terrain` from a borrowed style document with its declared `state` defaults, so callers no longer re-parse a reduced copy.
- **Measured** — ml2drender switched to these APIs plus typed `Paint`/`Layout` keys (no per-call `format!`): render-tests unchanged; Americana pan −3.1% instructions, OpenMapTiles Bright z14.5 −2.4% per render.
- **Open** — remove the duplicate camera/state builders on `EvalContext` once callers migrate; typed property outputs (overlaps the typed-columns work); a single paint evaluation path so `prepare_properties` need not return `Option`; promoteId/feature-state key helpers.

## 6. Validate owned styles without copying inline GeoJSON (implemented)

[`Style::parse`](../usage.md#validate-a-style-document) accepts owned `serde_json::Value`,
borrowed `&serde_json::Value`, and `Cow<'_, serde_json::Value>` through `StyleInput`.
Owned inputs move `sources` and `metadata` as `Style::parse_lenient` does without adding a
separate entry point. The moved collections can retain unused capacity.
`checked_owned_loading_moves_inline_data_and_metadata` in `tests/validate_document.rs`
checks that the feature array and metadata string keep their original allocations.
