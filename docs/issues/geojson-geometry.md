---
type: Issue
title: "GeoJSON geometry preprocessing for spatial expressions"
status: draft
---

# GeoJSON geometry preprocessing for spatial expressions

Status — API changes deferred. The [compatibility notes](../compatibility.md#geojson-geometry)
and [tile input guide](../usage.md#supply-tile-coordinates) now cover how to
use a host's tiled geometry.

`Feature::with_geojson_geometry` projects GeoJSON positions directly into Web
Mercator tile coordinates (extent 8192) by rounding world coordinates and
subtracting the tile origin. It does not clip to the tile buffer, simplify
segments by `tolerance`, wrap longitudes across the antimeridian, or normalize
polygon ring winding.

MapLibre GL JS tiles GeoJSON sources through `geojson-vt` before evaluating
`within` and `distance`. Because of that preprocessing, direct GeoJSON input
can produce different results near tile boundaries, across the antimeridian,
on dense geometries affected by simplification, or on polygons whose rings do
not follow MVT winding conventions.

## Proposed scope

- Decide whether `Feature::with_geojson_geometry` should remain a lightweight
  direct-projection helper or accept optional tiling parameters (`buffer`,
  `tolerance`, longitude wrapping, ring winding classification) for callers
  evaluating raw GeoJSON without a separate tiler.

## Checks before adoption

- Compare `within` and `distance` between MapLibre GL JS GeoJSON sources
  (with default `buffer` and `tolerance`) and `Feature::with_geojson_geometry`
  on features crossing tile edges, crossing ±180° longitude, containing holes
  or reversed rings, and containing dense curves.
- Measure any code-size and per-feature overhead before adding geometry
  preprocessing to the core crate, preserving `no_std` support and avoiding
  duplication with renderer-side GeoJSON tilers.
