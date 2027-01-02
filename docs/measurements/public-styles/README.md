---
type: Measurement
title: "Data-driven paint in 26 public styles"
status: stable
---

# Data-driven paint in 26 public styles

Measured 2026-12-31 at `541ee26` (0.2.4). The survey counts how often line and fill paint depends on the feature, and which of those properties fit two possible optimizations: separating class indices from values, and reusing endpoint values while zooming. It counts properties in styles. It does not measure time, features on screen or how widely a style is used.

The inputs are maintained styles from map providers and open-source projects, listed with their sources and digests in [styles.csv](styles.csv). Styles with fewer than 15 line and fill layers were left out, as were 11 that share more than half of their layer IDs or paint with a listed style, such as other themes of the same map. The [full counts](results.csv) are per style.

## Results

| Count | Result |
| --- | ---: |
| Line and fill layers visible by default | 4,163 |
| Layers with feature-dependent paint | 509 (12%) |
| Styles without any such layer | 17 of 26 |
| Solid lines | 2,309 |
| Solid lines with only feature-constant paint | 1,954 (85%) |
| Same, with gap, offset and blur always zero | 1,862 (81%) |

Styles fall into two groups. Most have no feature-dependent line or fill paint. In Americana, swisstopo, OpenRailwayMap, the GSI optimized style and the PDOK BRT style, more than half of the layers depend on the feature. A path for constant solid lines would cover a median of 97% of the solid lines in a style, but 11% in Americana, 7% in the GSI optimized style and none in swisstopo.

### Class indices

`PropertyValue::color_classification()` accepts 69 color properties. Of the 265 feature-dependent `line-color` values, 185 do not depend on zoom, and it accepts 46 of those. The other 139 are in Americana (86), the GSI optimized style (23), OpenRailwayMap (22) and swisstopo (8). Nested `match` and `case` expressions are common among them. Support for nested discrete rules would therefore reach more line colors than support for zoom interpolation, which could add at most the 80 that depend on zoom.

### Endpoints at z and z + 1

With an outermost zoom `interpolate`, stops at integer zooms and no zoom in its outputs, a width between z and z + 1 can be mixed from the two endpoint values with one factor per layer, including for exponential curves. This holds for 332 of the 396 widths that depend on both feature and zoom. Without Americana it holds for 55 of 119. The rest are in the GSI optimized style, so a renderer needs ordinary evaluation as a fallback. Both endpoints must also evaluate without falling back to the default.

## Limits

- The selection favors national mapping agencies and OpenStreetMap projects. It contains few commercial styles and no private ones.
- Americana has 277 of the 396 zoom-dependent widths and 715 of the 1,057 feature-dependent properties. Read totals together with the per-style counts.
- Layers toggled by `global-state` use the declared defaults. OpenRailwayMap has 418 line and fill layers but shows 47 of them by default.
- Symbols, circles, extrusions and dashed lines are not part of the solid-line counts.
- PDOK TOP10NL has an empty `center`, which strict parsing rejects. The survey reads it with `Style::parse_lenient_str`.

## Reproduction

The styles are not stored here because their licenses differ. Run from the repository root:

```sh
styles=$(mktemp -d)
tool=$(mktemp -d)
cp docs/measurements/public-styles/{fetch.mjs,styles.csv} "$tool"
npm install --prefix "$tool" @protomaps/basemaps@5.7.2
node "$tool/fetch.mjs" "$styles"
cp docs/measurements/public-styles/survey.rs examples/public_styles.rs
cargo run --locked --example public_styles -- "$styles"/*.json
rm examples/public_styles.rs
```

The download reports styles that changed since the survey. GitHub sources are pinned to commits, but hosted styles change without notice.
