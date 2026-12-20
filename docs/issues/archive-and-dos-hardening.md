# Hardening against untrusted archives, adversarial inputs, and UB

Status — partially addressed (bytecode verification on `Archive::restore` merged in PR #39; fuzzing, decode caps, compile budgets, hash-collision hardening, and Miri/sanitizers remain open as of `origin/main` `2eeec0f`).

`ml-style-vm` already bounds expression nesting depth (`128`), built strings
(`64 KiB`), `split` parts (`65,536`), and active `let` bindings (`16 MiB`),
validates restored bytecode invariants (`src/compiler/bytecode/verify.rs`), and
provides libFuzzer targets for expressions and styles (`fuzz/expression.rs`,
`fuzz/style.rs`). Several robustness gaps remain when handling untrusted styles,
cached archives, or multi-threaded hosts.

## Proposed scope

- **Untrusted `Archive` fuzzing and decode caps**: Add a `fuzz/archive.rs`
  libFuzzer target exercising `Archive::from_bytes` + `restore()` on arbitrary
  byte streams (including inputs whose checksum is fixed up to reach the inner
  decoder). Enforce explicit upper bounds on decoded table/vector counts
  alongside the bytecode verifier landed in PR #39.
- **Compile-time resource budgets**: Guard compilation passes (CSE, `match` /
  `step` table construction, `Ranges::build`, `FilterBatch` grouping, and
  `style::optimize`) against quadratic or exponential blowup on adversarial
  styles, with explicit limits tested alongside `tests/limits.rs`.
- **Adversarial hash-collision strategy**: `docs/usage.md` notes that internal
  fixed-seed hash tables do not resist crafted collision inputs. Evaluate an
  opt-in hardened hasher feature (or fallback cap) for server/multi-tenant
  environments that compile untrusted styles while keeping deterministic seeds
  for default builds.
- **Miri and sanitizer checks in CI**: Run `src/sync.rs` (including `no_std`
  spinlocks), `src/archive/`, and any `unsafe` code under Miri / ASan / UBSan on
  a scheduled or PR CI job.

## Checks before adoption

- `fuzz/archive.rs` runs without panics, OOMs, or timeouts on malformed,
  truncated, and checksum-valid mutated archives.
- Compile-time limits do not reject any real-world style in the benchmark corpus
  (`americana`, `liberty`, `bright`, `gsi`, etc.).
- Default build size, `no_std` compatibility, and steady-state evaluation
  benchmarks show no regression.
