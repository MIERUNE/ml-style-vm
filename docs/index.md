---
okf_version: "0.3"
title: ml-style-vm knowledge bundle
description: Architecture decisions, open design issues, and performance or compatibility measurements for ml-style-vm.
license: BSD-3-Clause
---

# Architecture decisions

* [ADR 0001](decisions/0001-bytecode-vm.md) - Keep the bytecode VM and remove the Cranelift JIT
* [ADR 0002](decisions/0002-reactive-state-and-control-api.md) - Preserve evaluation across declarative map updates
* [ADR 0003](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/0003-gl-js-compatible-defaults-and-quality-options.md) - Keep GL JS-compatible rendering by default and add opt-in quality options
* [ADR 0004](decisions/0004-structural-layer-edits.md) - Apply structural style changes from a map snapshot
* [ADR 0005](decisions/0005-open-knowledge-format.md) - Adopt Open Knowledge Format (OKF) v0.3 for repository knowledge records
* [ADR 0006](decisions/0006-backend-independent-evaluation.md) - Keep style evaluation independent of the host and rendering backend

# Open design issues

* [Issue index](issues/README.md) - Open design questions and related evidence

# Measurements

* [Measurement index](measurements/README.md) - Compatibility checks, benchmarks, and reproduction steps
* [Current renderer reports](https://github.com/MIERUNE/ml2drender/blob/main/docs/measurements/README.md) - Map sessions, rendering performance, and integration tools in ml2drender
* [Archived renderer integration](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/README.md) - Historical VM benchmarks and GL JS worker comparisons preserved at `833b028`
