# Validate renderer workloads before publishing comparisons

Status — open.

The [prototype](../measurements/renderer.md) checks ordered matches and selected
properties on real tiles. Keep scalar timings for diagnosis only.

- Compare filter grouping, layout sharing and property selection against a
  specific GL JS worker revision. Check handling of missing attributes in
  Americana and include a complete Liberty snapshot.
- Add sparse tiles and a multi-tile traversal with persistent plans. Check
  warmup convergence across processes and report dispersion.
- Confirm redistribution rights and pin fixtures before enabling scheduled CI.
  Keep renderer-wide claims separate from style evaluation measurements.

The [GL JS 6.23.0 call-site audit](gl-js-api.md) identifies where the
prototype differs from worker scheduling and which counts to capture next.
