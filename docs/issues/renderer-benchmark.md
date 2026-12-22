# Validate renderer workloads before publishing comparisons

Status — open.

The [prototype](../measurements/renderer.md) checks ordered matches and selected
properties on real tiles. Keep scalar timings for diagnosis only.

The [worker tile comparison](../measurements/worker-tiles.md) checks visible
layout families and ordered filter hits against GL JS across 129 tiles,
including sparse tiles. The test retains the compiled groups across tiles.
The [line paint check](../measurements/worker-tiles.md#line-paint-attributes)
also compares six properties against GL JS attribute buffers for one vertex
per ordered hit.

- Compare actual geometry ranges and bucket contents with the GL JS worker.
  Extend the attribute check to other layer types and cross-faded patterns.
  Check fractional minimum zooms and promoted IDs, and include a complete
  Liberty snapshot.
- Time a multi-tile traversal with persistent plans. Check warmup convergence
  across processes and report dispersion.
- Confirm redistribution rights and pin fixtures before enabling scheduled CI.
  Keep renderer-wide claims separate from style evaluation measurements.

The [GL JS 6.23.0 call-site audit](gl-js-api.md) identifies where the
prototype differs from worker scheduling and which counts to capture next.
