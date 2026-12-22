# Validate renderer workloads before publishing comparisons

Status — open.

The [prototype](../measurements/renderer.md) checks ordered matches and selected
properties on real tiles. Keep scalar timings for diagnosis only.

The [worker tile comparison](../measurements/worker-tiles.md) checks visible
layout families and ordered filter hits against GL JS across 129 tiles,
including sparse tiles. The test retains the compiled groups across tiles.
The [line paint check](../measurements/worker-tiles.md#line-paint-attributes)
also compares six properties per ordered hit and across [sorted GL JS line
vertex ranges](../measurements/worker-tiles.md#line-bucket-vertex-ranges).
A shared line fixture covers sparse state edits against full evaluation.

The [cold filter replay](../measurements/cold-bind/README.md) measures
initial binding and warm matching separately on a 21-view Americana path.
Check the cost of string membership tables on styles with fewer repeated
predicates and sparse string IDs.

The [line paint replay](../measurements/line-paint-cache/README.md)
checks repeated property combinations across zoom and tile boundaries.
Measure retained memory for wider rows and check reuse after tile eviction
on a longer traversal.

- Compare independently generated geometry and bucket contents with GL JS.
  Extend the attribute check to other layer types and cross-faded patterns.
  Check fractional minimum zooms and promoted IDs, and include a complete
  Liberty snapshot.
- Time a multi-tile traversal with persistent plans. Check warmup convergence
  across processes and report dispersion.
- Confirm redistribution rights and pin fixtures before enabling scheduled CI.
  Keep renderer-wide claims separate from style evaluation measurements.

The [GL JS 6.23.0 call-site audit](gl-js-api.md) identifies where the
prototype differs from worker scheduling and which counts to capture next.
