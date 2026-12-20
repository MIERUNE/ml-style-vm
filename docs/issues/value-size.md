# Evaluate shrinking `Value` from 72 bytes to 16–24 bytes

Status — open.

The [2026-12-19 comparison](../measurements/value-size.md#arc-prototype) measured
an Arc prototype on native and WASM. It reduced retained heap substantially
for attribute-heavy GeoJSON. A continuous color ramp still allocated once
per feature. A prepared palette removed this cost for fixed-zoom matches.
Before adopting the API change, test a direct color output path and
symbol-heavy tiles with matching source layers.

`Color` (`src/color/mod.rs`) stores four `f64` premultiplied channels (32 bytes)
plus an inline `Extra` enum (`[f64; 4]` + discriminant = 40 bytes) used only for
rare alpha-0 or out-of-sRGB colors. On the two tested targets both `Color`
and `Value` occupy **72 bytes**. Indirecting only `Color` leaves a 40-byte
`Value` because `Padding([f64; 4])` is still inline.

Potential beneficiaries include GeoJSON attributes, arrays, literals and
scan output buffers. MVT dictionaries use `TagValue` (24 bytes on arm64,
16 on wasm32), but renderer buckets can retain `Feature::id: Option<Value>`.
See the [layout and heap measurements](../measurements/value-size.md) (including
the Option A prototype benchmark and memory comparison against `9b2b75e`).
The prototype cut `Value` to 24 B (arm64) / 16 B (`wasm32`), reduced
`evaluate.wasm` peak linear memory by 38% (97 → 60 pages) and `styles.wasm` by
~6.7 KiB gzip, and sped up 38/118 native metrics by 5–24%. Remaining items to
resolve before adoption:

- Reuse exclusive `Arc<Color>` slots (`Arc::get_mut`) in `PropertyScan` for
  continuous feature-dependent color interpolation (currently allocates per
  feature: 5 → 9,428 allocs / 80.9 → 100.5 ns/feat).
- Investigate the native `color/interpolate-oklch` / `oklab` (+5.9–8.2%) and
  WASM `+simd128` `tags/*` (+6.5–14.3%) regressions.
- Update `tests/limits.rs` (or `estimated_bytes`) for the smaller `Value` size
  and plan the SemVer breaking change for `Value::Color` / `Value::Padding`.

## Proposed scope

- Evaluate shrinking `Value` to 24 bytes on 64-bit / 16 bytes on `wasm32` (bound
  by `Arc<str>` / `f64`) by indirecting `Color` and `Padding`:
  - **Option A (API change before 1.0)**: Store `Arc<Color>` or `Box<Color>` in
    `Value::Color` and `Arc<[f64; 4]>` or `Box<[f64; 4]>` in `Value::Padding`
    (keeping `Color: Copy` intact while shrinking `Value` directly).
  - **Option B (shrink `Color` itself)**: Indirect `Extra` inside `Color`
    (drops `Color: Copy`, shrinks `Color` from 72 bytes to 40 bytes, and
    combined with boxing `Color`/`Padding` in `Value` also cuts heap size for
    ordinary sRGB colors).
- Check whether `Value::Color` construction hot paths (color interpolation in
  paint scans) incur noticeable heap allocation overhead under Option A, or can
  reuse/pool buffers or keep `Color` unboxed on internal VM stacks while boxing
  only in `Value`.

## Checks before adoption

- Compare peak and retained bytes before and after the change on GeoJSON
  and matching OpenMapTiles data for Americana and Liberty. Include extra
  allocations, reference counts and repeated rendering on Native and WASM.
- Compare sharing preallocated `Palette::Prepared` colors with allocating
  sampled colors in `src/compiler/mod.rs`. Count actual allocations per scan.
- Benchmark `benches/color.rs`, `benches/styles.rs`, `benches/plans.rs`, and
  `benches/wasm.ts` to ensure color-interpolation hot paths do not regress.
- Document any public API or `Copy` trait change in the release notes and verify
  `cargo-semver-checks` expectations before stabilization.
