---
type: Issue
title: "Validate renderer workloads before publishing comparisons"
status: draft
---

# Validate renderer workloads before publishing comparisons

The open questions concern independent geometry, delivery to a browser
renderer and fixture coverage. The [benchmark contract](renderer-cooperation-and-roadmap.md#benchmark-contract)
defines equivalent inputs and outputs.

## Workloads checked

The [prototype](renderer.md) checks ordered matches and selected
properties on real tiles. Keep scalar timings for diagnosis only.

The [worker tile comparison](worker-tiles.md) checks visible
layout families and ordered filter hits against GL JS across 129 tiles,
including sparse tiles. The test retains the compiled groups across tiles.
The [line paint check](worker-tiles.md#line-paint-attributes)
also compares six properties per ordered hit and across [sorted GL JS line
vertex ranges](worker-tiles.md#line-bucket-vertex-ranges).
The [fill check](worker-tiles.md#fill-bucket-vertex-ranges)
adds three properties, outline fallback and a building sort test. Both
bucket fixtures cover sparse state edits against full evaluation.

The [vertex benchmark](worker-vertices.md) measures three
processes per style with persistent filter groups, GL JS geometry and
Wasm paint buffers copied to JS. It checks both scan lifetimes against
the original GL JS buckets before timing. The [shared decoder measurement](worker-pipeline.md)
covers the same output with one pass over selected feature tags and one
coordinate load per distinct source row. The [line and cache experiment](worker-cache.md)
adds feature-dependent line layouts, cross-faded dash arrays, clip metadata
and a measurement of the JS input retained at tile completion.
The [geometry and worker transfer experiment](worker-transfer.md)
counts active and pending coordinates, samples live JS heap during
tessellation and checks tile buffers sent by a Node worker.
The [dash streaming experiment](worker-dashes.md)
resolves entries in a bucket-local atlas as each feature arrives.
It separates removing the pending list from evicting shared coordinates.
The [bounded cache experiment](worker-bounded.md)
limits retained points across a tile. At 2,048 points, prioritizing
longer geometries loaded almost the same number of points as first fit
and opened 6,984 more rows across the 129 tiles.
The [shared atlas replay](worker-atlas.md) checks the
same cache policies with asynchronous dash placement. The worker can
release projected coordinates before the reply by retaining vertex ends
and pattern IDs. It already holds the layout and ordinary paint buffers
at that point.
The [concurrent tile replay](worker-concurrent.md)
builds up to eight tiles at once and compares three ways to send the
same buffers. Transferring original stores avoids packing but passes
their spare capacity to the receiver.
The [hybrid transfer experiment](worker-hybrid.md)
copies only stores that shrink by at least half. Across 129 line tiles
this cut total receiver capacity from 441 MB to 215 MB while copying
80 MB. The lifetime of those buffers in a browser remains open.

## Open comparisons

The [cold filter replay](../../measurements/cold-bind/README.md) measures
initial binding and warm matching separately on a 21-view Americana path.
Check the cost of string membership tables on styles with fewer repeated
predicates and sparse string IDs.

The [line paint replay](line-paint-cache/README.md)
checks repeated property combinations across zoom and tile boundaries.
Measure retained memory for wider rows and check reuse after tile eviction
on a longer traversal.

- Compare independently generated geometry and bucket contents with GL JS.
  Extend the attribute check to other layer types and cross-faded patterns.
  Check fractional minimum zooms and promoted IDs, and include a complete
  Liberty snapshot.
- Measure the complete renderer message with bucket metadata, query data
  and GPU uploads. Compare receiver memory after tile retention and eviction
  under browser scheduling with the synchronized Node batches.
- Confirm redistribution rights and pin fixtures before enabling scheduled CI.
  Keep renderer-wide claims separate from style evaluation measurements.

The [GL JS 6.23.0 call-site audit](gl-js-api.md) identifies where the
prototype differs from worker scheduling and which counts to capture next.
