---
type: Issue
title: "GeoJSON geometry preprocessing for spatial expressions"
status: deprecated
---

# GeoJSON geometry preprocessing for spatial expressions

Resolved in the borrowed spatial API. The host supplies geometry for each feature. The VM parses and prepares the GeoJSON target written in the expression. It retains the tile algorithms for hosts that need compatible results.

Direct projection can differ from the geometry produced by a tiler near tile edges, across the antimeridian, on dense curves and on polygons with holes. A renderer can now reuse its own clipped and simplified paths. See [GeoJSON compatibility](../compatibility.md#geojson-geometry) and the [spatial input example](../usage.md#supply-tile-coordinates).
