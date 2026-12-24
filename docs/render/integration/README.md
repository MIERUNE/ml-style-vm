# Renderer integration

Start with the [integration roadmap](renderer-cooperation-and-roadmap.md) for open API questions and the [benchmark checklist](renderer-benchmark.md) for the inputs and outputs each comparison must cover. The [GL JS call-site audit](gl-js-api.md) shows where a renderer consumes style results. [ADR 0003](0003-gl-js-compatible-defaults-and-quality-options.md) explains ml2drender's default rendering quality and opt-in settings.

## From style evaluation to rendered frames

| Question | Evidence |
| --- | --- |
| How much time goes into evaluation and data conversion? | Compare [decoded tiles](renderer.md) with [MVT bytes to JavaScript arrays](boundary.md). |
| Do typed paint columns save time across a frame? | Compare [zoom endpoints](composite-endpoints.md), [Chicago frame replays](typed-paint-frames/README.md) and [line paint caching](line-paint-cache/README.md). |
| Do scan changes preserve rendered output? | Check [filter zoom migration](filter-zoom-migration.md) and [symbol order and property scans](symbol-order-and-scans.md). |
| What changes when the renderer supplies geometry on demand? | Compare [spatial evaluation, preparation and frame time](spatial-host.md). |
| How does optimizing for size affect rendering speed? | See [linked Wasm size and CPU time](renderer-wasm-size.md). |

## GL JS workers

Start with the [worker tile checks](worker-tiles.md) for fixtures and matching criteria. Follow the same tiles through [vertex buffer construction](worker-vertices.md), [shared MVT decoding](worker-pipeline.md), [line layout and cache lifetime](worker-cache.md) and [geometry release and worker transfer](worker-transfer.md).

For dashed lines, compare [streaming geometry](worker-dashes.md), [bounded caches](worker-bounded.md) and [shared atlas placement](worker-atlas.md). For multiple tiles, compare [concurrent delivery](worker-concurrent.md) and [hybrid transfers](worker-hybrid.md).

See the [measurement index](../../measurements/README.md) for VM benchmarks and the [issue index](../../issues/README.md) for related design questions.
