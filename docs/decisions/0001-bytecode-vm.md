---
type: ADR
title: "ADR 0001. Keep the bytecode VM and remove the Cranelift JIT"
status: stable
---

# ADR 0001. Keep the bytecode VM and remove the Cranelift JIT

Accepted on 2026-12-15

## Decision

Use the same bytecode VM on native targets and WebAssembly. Keep the tree
evaluator for unsupported expressions and failed runtime checks. Remove the
optional Cranelift backend and its compilation controls.

## Context

A style can run over millions of features, so compiling a frequently used
expression to machine code looked promising. But the VM already benefits
from constant folding, common subexpression elimination and zoom specialization.
Dictionary lookups and cached results reduce the work that reaches either
backend. A cache hit saves the entire execution, including any potential JIT gain.

## Evidence

We measured standalone evaluation on an Apple Silicon Mac. Each run loaded
one style and reused it across 213 OpenMapTiles tiles from Tokyo and Berlin,
or 50 tiles for GSI. We scanned features per layer, evaluated filters, then
evaluated feature-dependent paint and layout expressions for matching features.
The harness skipped geometry-dependent expressions and layers with
geometry-dependent filters. It did not use batched filter plans.

Median thread CPU time in milliseconds over six runs, including style setup
and native compilation, excluding tile decoding, I/O and rendering.
The two adaptive settings count uncached VM executions per eligible program.
Evaluation result hashes agreed across configurations.

| Style | VM only | JIT after 16,384 (former default) | JIT after 4,096 |
| --- | ---: | ---: | ---: |
| Americana | 1,619 | 1,402 | 1,365 |
| GSI | 44.7 | 52.3 | 47.4 |
| Liberty | 221.5 | 222.6 | 223.6 |
| Bright | 227.8 | 227.8 | 226.8 |

Americana benefited from native compilation. Lowering the threshold to
4,096 cut time by about 16% relative to the VM alone. GSI still took about
6% longer, and Liberty and Bright changed by less than 1%. Choosing the
threshold by bytecode length did not improve on 4,096 across these styles.

In a separate Americana experiment, reusing the last successful predicate
result for identical inputs within a scan brought the VM to 1,145 ms and
the default adaptive JIT to 1,210 ms. This was a prototype. The comparison
illustrates how avoiding repeated evaluation can change the benefit of JIT
compilation.

## Consequences

We give up native speedups on some computation-heavy styles. In return we
avoid executable memory management, platform-specific code generation,
a separate compilation policy API and another backend to verify. VM and
compiler improvements benefit both native and WebAssembly users.

Revisit this decision if representative workloads spend substantial time
executing uncached bytecode and a native backend consistently reduces total
CPU time after compilation costs. Compare against the current VM with the
same reuse optimizations and verify identical results. See the
[benchmark guide](../benchmarks.md) for the maintained workloads. The
historical JIT comparison used a separate experimental harness.
