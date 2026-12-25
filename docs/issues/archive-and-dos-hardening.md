---
type: Issue
title: "Resource limits and archive checks"
status: draft
---

# Resource limits and archive checks

Archives still require a trusted source. Compilation and evaluation budgets,
longer fuzz runs and concurrency testing remain open.

## Existing checks

The [JSON text entry points](../usage.md#choose-a-json-entry-point) reject
more than 127 nested containers before deserialization. The [limits suite](../../tests/limits.rs)
checks deeply nested text on a small stack. The separate
[expression limits](../usage.md#expression-evaluation-limits) apply during compilation
and evaluation.

Restored programs pass through the [bytecode verifier](../development.md#bytecode-verification-and-testing-features).
CI runs the [archive fuzzer](../../fuzz/archive.rs) on raw and checksum-repaired
inputs and saves failures for [replay](../development.md#seeds-and-targets).
The [wire decoder](../../src/archive/codec.rs) enforces a 64 MiB accounting budget (`LIMIT`), `DEPTH = 192` decoder
frames with transitive DAG height tracking (`Reader::index`),
cumulative per-record expanded-weight tracking (`MAX_WEIGHT = 262_144`,
rejecting exponential `Tag::Array`, `Tag::Object`, and `Tag::Binding` DAGs
measured in [archive-dag-dos.md](../measurements/archive-dag-dos.md)),
per-vector count checks against remaining input bytes and `budget`
(`Reader::count`) with `Vec::with_capacity(n.min(4096))`,
canonical LEB128 scalars, sorted `PropertyKeys`, and duplicate map-key
rejection.

## Structural comparisons

Resolved for `Value`, `Object` and `GlobalState`. Rust callers can construct
deep or shared values directly, bypassing JSON and archive limits. Structural
comparison now uses an explicit stack and remembers pairs of container
allocations across the comparison. Scratch space grows with nesting depth
and the number of distinct pairs. Cache comparisons still use reference
identity for containers of values. See the [regression checks](../measurements/archive-dag-dos.md#structural-comparison-of-runtime-values).

## Variable lookup and compilation scaling

The parser indexes names in scopes with at least 64 bindings, removing the quadratic reverse scans measured in [wide let expressions](../measurements/let-bindings.md). A follow-up [scaling audit](../measurements/compile-scaling.md) across `match`, `step`, `interpolate`/CSE, `case`, `in`, `Ranges::build`, `Style::parse`, `validate`/`lint`, `style::optimize`, `style::migrate`, `LayerEditor`, `PropertyPlan` and `let`-DAG constraint analysis found linear scaling across all checked passes once second-level `FilterPlan` dispatch reused its scratch mask across groups. Worst-case depth-127 `Style::parse_str` compilation, evaluation and drop now also run in CI on 1 MiB native and Wasm stacks.

## Open work

- **Evaluation budgets.** Consider optional limits on evaluation steps, membership list lengths and the number of vertices in `within` and `distance` inputs. Check their impact on real styles and geometry.
- **Panic checks.** Review indexing, slicing and unchecked assumptions in parsers, geometry, color conversion, locale handling and archive decoding. Use longer fuzz runs to check paths missed by the smoke tests.
- **Adversarial hash-collision strategy**: `src/hash.rs` uses `foldhash::fast::FixedState` for reproducible iteration (`docs/usage.md` notes this does not resist crafted collision inputs). Evaluate an opt-in hardened hasher feature (or fallback cap) for server/multi-tenant environments that compile untrusted styles while keeping deterministic seeds for default builds.
- **Miri and sanitizer checks in CI**: Although the crate itself uses `#![forbid(unsafe_code)]`, run `src/sync.rs` (especially `no_std` `spin` locks), `src/archive/`, and `hashbrown`/`foldhash` integrations under Miri / ASan / UBSan on a scheduled or PR CI job.

## Checks before adoption

- `fuzz/archive.rs` runs without panics, OOMs, or timeouts on malformed,
  truncated, and checksum-valid mutated archives.
- Compile-time limits do not reject any real-world style in the benchmark corpus
  (`americana`, `liberty`, `bright`, `gsi`, etc.).
- Default build size, `no_std` compatibility, and steady-state evaluation
  benchmarks show no regression.
