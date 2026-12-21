# Hardening against untrusted archives, adversarial inputs, and UB

Status — partially addressed (bytecode verification on `Archive::restore` merged in PR #39; archive fuzz smoke testing enabled in CI; further resource and concurrency testing remains open).

`ml-style-vm` already enforces `#![forbid(unsafe_code)]` (`src/lib.rs:1`),
bounds expression nesting depth (`MAX_JSON_DEPTH = 128`), built strings
(`64 KiB`), `split` parts (`65,536`), and active `let` bindings (`16 MiB`),
validates restored bytecode invariants (`src/compiler/bytecode/verify.rs`), and
provides libFuzzer targets for expressions, styles and archives (`fuzz/expression.rs`,
`fuzz/style.rs`, `fuzz/archive.rs`). In `src/archive/`, the wire decoder (`src/archive/codec.rs`)
already enforces a 64 MiB accounting budget (`LIMIT`), `DEPTH = 192` decoder
frames with transitive DAG height tracking (`Reader::index`, lines 171–179),
cumulative per-record expanded-weight tracking (`MAX_WEIGHT = 262_144`,
rejecting exponential `Tag::Array`, `Tag::Object`, and `Tag::Binding` DAGs
measured in [archive-dag-dos.md](../measurements/archive-dag-dos.md)),
per-vector count checks against remaining input bytes and `budget`
(`Reader::count`, lines 184–191) with `Vec::with_capacity(n.min(4096))`,
canonical LEB128 scalars, sorted `PropertyKeys`, and duplicate map-key
rejection. Several robustness gaps remain when handling untrusted styles,
cached archives, or multi-threaded hosts.

## Structural comparisons

Resolved for `Value`, `Object` and `GlobalState`. Rust callers can construct
deep or shared values directly, bypassing JSON and archive limits. Structural
comparison now uses an explicit stack and remembers pairs of container
allocations across the comparison. Scratch space grows with nesting depth
and the number of distinct pairs. Cache comparisons still use reference
identity for containers of values. See the [regression checks](../measurements/archive-dag-dos.md#structural-comparison-of-runtime-values).

## Proposed scope

- ~~**Archive fuzz smoke test**~~: CI now exercises raw and checksum-repaired
  inputs and saves failures for replay. Longer campaigns and corpus quality
  remain separate work. The trusted-cache API contract is unchanged.
- **Compile-time resource budgets**: Guard compilation passes (CSE, `match` /
  `step` table construction, `Ranges::build`, `FilterBatch` grouping, and
  `style::optimize`) against quadratic or exponential blowup on adversarial
  styles, with explicit limits tested alongside `tests/limits.rs`.
- **Adversarial hash-collision strategy**: `src/hash.rs` uses
  `foldhash::fast::FixedState` for reproducible iteration (`docs/usage.md`
  notes this does not resist crafted collision inputs). Evaluate an opt-in
  hardened hasher feature (or fallback cap) for server/multi-tenant
  environments that compile untrusted styles while keeping deterministic seeds
  for default builds.
- **Miri and sanitizer checks in CI**: Although the crate itself uses
  `#![forbid(unsafe_code)]`, run `src/sync.rs` (especially `no_std` `spin`
  locks), `src/archive/`, and `hashbrown`/`foldhash` integrations under Miri /
  ASan / UBSan on a scheduled or PR CI job.

## Checks before adoption

- `fuzz/archive.rs` runs without panics, OOMs, or timeouts on malformed,
  truncated, and checksum-valid mutated archives.
- Compile-time limits do not reject any real-world style in the benchmark corpus
  (`americana`, `liberty`, `bright`, `gsi`, etc.).
- Default build size, `no_std` compatibility, and steady-state evaluation
  benchmarks show no regression.
