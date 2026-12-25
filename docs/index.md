---
okf_version: "0.3"
title: ml-style-vm knowledge bundle
description: Architecture decisions, open design issues, and performance or compatibility measurements for ml-style-vm.
license: BSD-3-Clause
---

# Architecture decisions

* [ADR 0001](decisions/0001-scope.md) - Backend-independent style evaluation
* [ADR 0002](decisions/0002-bytecode.md) - Bytecode-based expression evaluation
* [ADR 0003](decisions/0003-incremental-evaluation.md) - Incremental evaluation and semantic equivalence
* [ADR 0004](decisions/0004-layer-edits.md) - Atomic structural style edits

# Open design issues

* [Issue index](issues/README.md) - Open design questions and related evidence

# Measurements

* [Measurement index](measurements/README.md) - Compatibility checks, benchmarks, and reproduction steps
* [Current renderer reports](https://github.com/MIERUNE/ml2drender/blob/main/docs/measurements/README.md) - Map sessions, rendering performance, and integration tools in ml2drender
* [Archived renderer integration](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/README.md) - Historical VM benchmarks and GL JS worker comparisons preserved at `833b028`
