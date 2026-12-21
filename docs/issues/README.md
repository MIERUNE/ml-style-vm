# Open issues and working tracks

This directory tracks open design questions, performance work, hardening tasks,
and benchmark infrastructure for `ml-style-vm`. See [ADR 0001](../adr/0001-bytecode-vm.md)
for accepted architectural decisions and [`docs/measurements/`](../measurements/)
for reproducible measurements.

## Open tracks

### Renderer API and performance
- [renderer-cooperation-and-roadmap.md](renderer-cooperation-and-roadmap.md) — P0 typed SoA output, P1 composite two-zoom evaluation, and remaining renderer integration proposals.
- [gl-js-api.md](gl-js-api.md) — MapLibre GL JS 6.23.0 call-site audit used as an API design litmus test.
- [vm-perf-and-tooling.md](vm-perf-and-tooling.md) — Fallback telemetry, dictionary pre-evaluation, and benchmark tooling.
- [renderer-benchmark.md](renderer-benchmark.md) — Cross-engine real-tile benchmark validation checklist.

### Hardening and verification
- [archive-and-dos-hardening.md](archive-and-dos-hardening.md) — Remaining compile-time resource budgets, hash-collision strategy, and Miri/sanitizer CI.
- [formal-vm-equivalence.md](formal-vm-equivalence.md) — Bounded Kani/Z3 verification and grammar-based differential fuzzing.
- [perf-hardening-formalization.md](perf-hardening-formalization.md) — Broader performance, hardening, formalization, and infrastructure roadmap.

### Deferred spec extensions
- [geojson-geometry.md](geojson-geometry.md) — Deferred GeoJSON tiling/preprocessing semantics for spatial expressions.
- [intl.md](intl.md) — `intl-collator` landed (PR #38); `intl-number` remains deferred.
