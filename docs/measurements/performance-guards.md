---
type: Measurement
title: "Performance check baselines"
status: stable
---

# Performance check baselines

Measured on macOS arm64, Rust 1.100.1 and Node 26.13.0 on 2026-12-19.
The library sources were at b4db3eb. The measurements use the test and
benchmark harnesses introduced alongside this record.

## Allocation requests

Run `cargo test --release --locked --test allocations -- --nocapture`.
The test excludes warmup and caller-owned input and output buffers.

| Workload | Allocations | Bytes requested |
| --- | ---: | ---: |
| Compile one line layer | 69 | 9,089 |
| Concatenate a label, 10,000 rows per input type | 30,000 | 560,000 |
| Direct filter, 10,000 rows per input type | 0 | 0 |
| Filter scan, 10,000 rows per input type | 0 | 0 |
| One filter batch of 10,000 rows per input type | 0 | 0 |
| Two paint properties, 10,000 rows per input type | 0 | 0 |

Object and tag-backed inputs gave the same counts. Only the zero-allocation
workloads enforce budgets. The label case concatenates a constant prefix and
a short class string. Its cost depends on the input and allocator.

## Same-revision comparison

Run `node scripts/bench.ts .` from the checkout with the
`wasm32-unknown-unknown` target installed. Both sides build the same sources
independently. No change cleared both the 5% and adjusted significance
thresholds in 20 pairs for 118 native and 152 WASM metrics. Both WASM modes
used at most 97 linear memory pages on each side. This is a check of the
measurement procedure.
