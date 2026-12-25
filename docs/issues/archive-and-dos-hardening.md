---
type: Issue
title: "Resource limits and archive checks"
status: draft
---

# Resource limits and archive checks

Archives still require a trusted source. Compilation and evaluation budgets, longer fuzz runs and concurrency testing remain open. See the [security policy](../../SECURITY.md) for host responsibilities.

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

## External style input

[StyleLimits](../usage.md#limit-style-input) and the [CLI options](../style-tools.md#limit-cli-input) let hosts cap input bytes, JSON values and layers before compilation. The first two checks run before constructing the JSON tree. The layer count applies to the decoded document. All three limits are opt-in, and none apply retroactively to a caller-supplied JSON tree.

To reproduce the boundary check, use the [renderer style files](../measurements/renderer.md#reproduce-the-traversal) and the bundled roads example. Compare the exit status and stdout of `ml-style validate FILE` with and without the three limits below. Count the root and every array element and object value recursively, including containers. At the exact limits the results matched. Lowering any one limit by one returned status 2 with empty stdout.

| Style | `--max-bytes` | `--max-values` | `--max-layers` |
| --- | ---: | ---: | ---: |
| Americana | 1,141,526 | 183,089 | 384 |
| Liberty | 43,311 | 4,670 | 111 |
| Positron | 24,337 | 2,129 | 50 |
| [Roads](../examples/roads.json) | 481 | 35 | 1 |

Native hosts can opt into `randomized-hash` for [VM hash tables](../../src/hash.rs). One standard library hash builder per process keeps precomputed keys consistent across threads. Default builds retain deterministic hashing. Hosts still need input limits in both configurations.

For a default-build size check, compare `d21e27b` with this change using Rust 1.100.1 and `RUSTFLAGS="-C target-feature=+simd128" cargo build --locked --release --target wasm32-unknown-unknown --bench styles`. The resulting Wasm measured 1,709,065 and 1,701,782 bytes respectively, or 570,249 and 567,987 bytes with Python 3.9 `gzip.compress(data, compresslevel=9, mtime=0)`. The benchmark takes parsed JSON and does not exercise the new text limits. This checks size for an existing consumer only. Build paths and code layout can affect the exact difference.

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
- **Concurrency and sanitizers.** The [weekly Miri checks](../development.md#miri) cover selected paths. Broader concurrency checks for `no_std` locks and sanitizer coverage remain open.

## Checks before adoption

- `fuzz/archive.rs` runs without panics, OOMs, or timeouts on malformed,
  truncated, and checksum-valid mutated archives.
- Compile-time limits do not reject any real-world style in the benchmark corpus
  (`americana`, `liberty`, `bright`, `gsi`, etc.).
- Default build size, `no_std` compatibility, and steady-state evaluation
  benchmarks show no regression.
