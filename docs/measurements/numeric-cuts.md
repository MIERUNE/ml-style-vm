---
type: Measurement
title: Kani proofs for numeric comparisons and filter evaluation
status: stable
---

# Kani proofs for numeric comparisons and filter evaluation

## Single-threshold comparisons

On 2026-12-24, Kani 0.69.0 (CBMC 6.11.0, Rust beta-2026-12-22) verified all three harnesses on macOS arm64. The working tree was based on `d5986c3` with the Kani migration applied. The previous SMT model returned `unsat` before the migration.

Follow the [setup instructions](../development.md#kani-proofs), then run `cargo kani --lib --output-format terse`. Each of these three harnesses takes an arbitrary finite threshold and arbitrary binary64 inputs, including signed zeros, subnormals, infinities and NaNs.

| Harness | What it checks | Mutation detected |
| --- | --- | --- |
| [property_bounds](../../src/constraints/property.rs) | Closed bounds agree with all four positive order comparisons. | In `order_bounds`, start the `Gt` range at `n` instead of `n.next_up()`. |
| [zoom_bounds](../../src/constraints/mod.rs) | Check the successor identities before clipping and all six comparisons after clipping to any nonempty half-open domain. | In `zoom_ranges`, compute `hi` as `n.min(domain.end)`. |
| [bucket_comparisons](../../src/compiler/bytecode/proofs.rs) | Bucket zero holds exactly the NaNs. Two inputs in the same bucket agree on the comparison. The search has at most three starts including negative infinity. | In `Ranges::cuts`, return `(n, None)` for `Le` and `Gt`. |

To reproduce the negative control, apply the three mutations in a disposable copy and rerun the command. Each harness failed its comparison assertion in the mutated copy.

The zoom proof ends before storage in `Zooms`. An exploratory check of the two-range `Ne` case reported a mismatch after vector storage that did not reproduce in native Rust for the reported input. The cause remains open. The [boundary tests](../../tests/boundary_soundness.rs) exercise storage and full VM tables, including combinations of thresholds.

## VM and filter invariants

The same environment verified eight additional harnesses on 2026-12-24. Run `time cargo kani --lib -j 2 --output-format terse` after setup. All 11 passed in 20.1 seconds with a warm build on macOS arm64. A sequential run reported 25.9 seconds summed across harnesses and took 35.9 seconds including compilation and driver overhead. These are local observations, not CI time limits.

| Harness | Scope | Mutation detected |
| --- | --- | --- |
| [packed_key_roundtrip](../../src/compiler/fused/plan/many/proofs.rs) | For up to 16 keys fitting in 64 bits, an unused slot reads zero. Writing a valid dictionary index over any old word returns the index plus one. | Drop the left shift of the new value in `PackedFields::replace`. |
| [packed_key_noninterference](../../src/compiler/fused/plan/many/proofs.rs) | A write preserves every other slot and the optional two geometry bits. | Same missing shift. |
| [numeric_intersection_sound](../../src/constraints/property.rs) | Intersection of two nonempty closed intervals gives exact membership and detects disjoint intervals. | Take the smaller lower bound. |
| [numeric_union_sound](../../src/constraints/property.rs) | The enclosing interval retains both inputs and takes its endpoints from them. It may include a gap. | Take the larger lower bound. |
| [comparison_encoding_roundtrip](../../src/compiler/bytecode/proofs.rs) | All 32 slots and six comparison operators round-trip. Fast decoding agrees with checked decoding on accepted bytes. Equality operands also round-trip. | Decode operator 4 as `Lt` in `unpack_cmp_fast`. |
| [filter_mask_sound](../../src/compiler/fused.rs) | All 31 result bits agree with slot queries and ascending iteration. Fallback cannot reject a feature early. | Remove `FALLBACK` from the mask in `may_match`. |
| [insert_range_cut](../../src/compiler/bytecode/proofs.rs) | Adding a cut to a sorted prefix of zero to three cuts preserves strict ordering and set membership, including duplicates. | Insert duplicates unconditionally. |
| [multiple_cut_lookup](../../src/compiler/bytecode/proofs.rs) | For one to four sorted cuts plus negative infinity, the bucket representative lies on the same side of every cut as the input. NaNs select bucket zero. | Replace `<=` with `<` in `Ranges::bucket`. |

Apply the seven distinct edits together in a disposable copy and rerun the command. All eight new harnesses and the original `bucket_comparisons` failed. The original property and zoom checks still passed.

Two comparisons require at most four cuts. Separating insertion from lookup keeps the solver cost bounded. These proofs do not cover the full table builder, the 64-cut limit, or cache reuse across dictionaries. [Filter tests](../../tests/filter_many.rs) cover dictionary changes and last-valid-tag selection.
