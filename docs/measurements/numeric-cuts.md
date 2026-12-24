---
type: Measurement
title: Kani proofs for numeric comparisons and filter evaluation
status: stable
---

# Kani proofs for numeric comparisons and filter evaluation

## Single-threshold comparisons

On 2026-12-24, Kani 0.69.0 and CBMC 6.11.0 verified all 11 harnesses on macOS arm64 on the migration based on `8fbdc9e`. All 11 also passed after merging `d5986c3`. The harnesses exercise the Rust implementation directly. The previous SMT model covered the single-threshold rules.

Follow the [setup instructions](../development.md#kani-proofs), then run `cargo kani --lib -j 2 --output-format terse`. Each of these three harnesses takes an arbitrary finite threshold and arbitrary binary64 inputs, including signed zeros, subnormals, infinities and NaNs.

| Harness | What it checks | Mutation detected |
| --- | --- | --- |
| [property_bounds](../../src/constraints/property.rs) | Closed bounds agree with all four positive order comparisons. | In `order_bounds`, start the `Gt` range at `n` instead of `n.next_up()`. |
| [zoom_bounds](../../src/constraints/mod.rs) | Check the successor identities before clipping and all six comparisons after clipping to any nonempty half-open domain. | In `zoom_ranges`, compute `hi` as `n.min(domain.end)`. |
| [bucket_comparisons](../../src/compiler/bytecode/proofs.rs) | Bucket zero holds exactly the NaNs. Two inputs in the same bucket agree on the comparison. The search has at most three starts including negative infinity. | In `Ranges::cuts`, return `(n, None)` for `Le` and `Gt`. |

To reproduce the negative control, apply the three mutations in a disposable copy and rerun the command. The initial migration on `8d31ac2` detected all three mutations.

The zoom proof ends before storage in `Zooms`. An exploratory check of the two-range `Ne` case reported a mismatch after vector storage that did not reproduce in native Rust for the reported input. The cause remains open. The [boundary tests](../../tests/boundary_soundness.rs) exercise storage and full VM tables, including combinations of thresholds.

## VM and filter invariants

The first prototype used the comparison decoder at `8d31ac2`. The current fast decoder returns a raw tag. The proof also checks the tag and slot against the original byte and checks that the verifier accepts precisely tags 0 through 5.

| Harness | Scope | Mutation detected |
| --- | --- | --- |
| [packed_key_roundtrip](../../src/compiler/fused/plan/many/proofs.rs) | For up to 16 keys fitting in 64 bits, an unused slot reads zero. Writing a valid dictionary index over any old word returns the index plus one. | Drop the left shift of the new value in `PackedFields::replace`. |
| [packed_key_noninterference](../../src/compiler/fused/plan/many/proofs.rs) | A write preserves every other slot and the optional two geometry bits. | Same missing shift. |
| [numeric_intersection_sound](../../src/constraints/property.rs) | Intersection preserves exact membership and detects disjoint or empty inputs. | Omit both input emptiness checks in the expected result. |
| [numeric_union_sound](../../src/constraints/property.rs) | The enclosing interval retains both inputs and takes its endpoints from them. It may include a gap. | Take the larger lower bound. |
| [comparison_encoding_roundtrip](../../src/compiler/bytecode/proofs.rs) | All 32 slots and six comparison operators round-trip. Fast decoding agrees with checked decoding on accepted bytes. Equality operands also round-trip. | Change the tag shift from 5 to 6 in `unpack_cmp_fast`. |
| [filter_mask_sound](../../src/compiler/fused.rs) | All 31 result bits agree with slot queries and ascending iteration. The fallback bit overrides any combination of low bits. | Use equality with the sentinel for both slot queries and iteration. |
| [insert_range_cut](../../src/compiler/bytecode/proofs.rs) | Adding a cut to a sorted prefix of zero to three cuts preserves strict ordering and set membership, including duplicates. | Insert duplicates unconditionally. |
| [multiple_cut_lookup](../../src/compiler/bytecode/proofs.rs) | For one to four sorted cuts plus negative infinity, the bucket representative lies on the same side of every cut as the input. NaNs select bucket zero. | Replace `<=` with `<` in `Ranges::bucket`. |

The interval proofs allow reversed endpoints and infinities. A NaN query is valid, while NaN endpoints cannot arise from finite thresholds and their adjacent floats. Production discards impossible branches before union. The proof for the enclosing interval requires conservative membership only, even for empty inputs. It does not require a tight set union.

To reproduce the negative control on this revision, apply the mutations in the intersection, union, comparison encoding and filter mask rows to a disposable checkout and rerun the same command. Exactly those four harnesses failed. The other seven passed. The original prototype also detected the packed-key, insertion and bucket lookup mutations in the table.

Two comparisons require at most four cuts. Separating insertion from lookup keeps the solver cost bounded. These proofs do not cover the full table builder, the 64-cut limit, or cache reuse across dictionaries. [Filter tests](../../tests/filter_many.rs) cover dictionary changes and last-valid-tag selection.

## Archive LEB128 and JavaScript numeric operations

On 2026-12-24, Kani 0.69.0 and CBMC 6.11.0 verified all 15 harnesses on macOS arm64 on top of `2b3b884` with `cargo kani --lib --features archive -j 2 --output-format terse` in 50 seconds total (10.5 seconds compile, ~39.5 seconds verification). The four new harnesses cover the archive canonical LEB128 scalar codec and the JavaScript-compatible numeric helpers (`js_round`, `js_min` and `js_max`).

| Harness | Scope | Verification time | Mutation detected |
| --- | --- | ---: | --- |
| [leb128_roundtrip](../../src/archive/codec.rs) | Every `u16`, `u32` and `u64` encodes within 3, 5 or 10 bytes, decodes back with zero remaining bytes, and leaves an arbitrary trailing byte untouched. | 14.5 s | Change `while n >= 128` to `while n > 128` in `put_leb128`. |
| [leb128_canonical](../../src/archive/codec.rs) | For arbitrary byte slices up to 4, 6 or 11 bytes (`u16`, `u32`, `u64`), any accepted prefix re-encodes to the exact consumed bytes, rejecting trailing zeros, overflows and overlong streams. | 7.2 s | Drop `shift > 0 && b == 0` in `get_leb128`. |
| [js_round_sound](../../src/value/number.rs) | For all binary64 inputs, preserves NaN, infinities, signed zeros and exact integers with `|x| >= 2^52`, rounds finite values with `|x| < 2^52` to an exact `i64`-representable integer with `-0.5 < r - x <= 0.5`, and keeps the input sign on zero outputs. | 5.6 s | Drop `.copysign(value)` in `js_round`. |
| [js_min_max_sound](../../src/value/number.rs) | For all binary64 pairs, propagates NaN, is bit-exact commutative, satisfies `min <= a, b <= max`, returns one of the two input bit patterns, and orders `-0.0` below `+0.0`. | 0.4 s | Drop `a == b && a.is_sign_negative()` in `js_min`. |

During verification of `js_round_sound`, Kani flagged `NaN on subtraction` in `value - lower` for non-finite inputs (`±∞ - ±∞` and `NaN - NaN`). Adding an early `if !value.is_finite() { return value; }` guard in `js_round` avoids the invalid floating-point subtraction and makes all 57 checks pass.

To reproduce the negative control, apply the `get_leb128`, `js_round` and `js_min` mutations in a disposable copy and run the four harnesses: `leb128_canonical`, `js_round_sound` and `js_min_max_sound` fail while `leb128_roundtrip` still passes. Applying the `put_leb128` mutation in the same copy causes `leb128_roundtrip` to fail across all three integer widths.

An exploratory end-to-end two-comparison `Ranges` mask harness (`Ranges::add_cuts` plus `starts.insert(0, f64::NEG_INFINITY)` and mask table lookup) exceeded 60 seconds in CBMC without converging and was omitted to keep the CI budget bounded.
