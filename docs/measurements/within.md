---
type: Measurement
title: "Polygon containment"
status: stable
---

# Polygon containment

On 2026-12-23 we compared the edge scan in `7889c1b` with the early
rejection and single-block changes on Apple Silicon (macOS, Rust 1.100.1,
Node 26.13.0). The geometry sources were unchanged between that baseline
and the PR base `91c5e59`. These are expression timings for a warm polygon.

| Input | Native baseline → trial (ns) | Wasm change, run 1 | Wasm change, run 2 |
| --- | ---: | ---: | ---: |
| Point | 50.80 → 33.42 | −12.51% | −13.33% |
| LineString | 82.02 → 59.18 | −9.37% | −10.61% |

To repeat the native workload, run `cargo bench --locked --bench spatial`
on each revision and compare the two `within` rows. The benchmark also
exercises `distance`, which shares the boundary predicate. The table
reports separate paired trials using the same geometry.

The Wasm trials used a local SIMD harness with the same 256-edge ring,
point and two-point line as `benches/spatial.rs`. For each run we started
eight Node processes with `--no-liftoff --no-wasm-lazy-compilation`.
Each process loaded two copies of each version in rotating order. Each
pair contributed the median relative change across 12 rounds of 32,768
evaluations. The table gives the median of the 16 paired results per run.
Pairs within a process share the same runtime.
