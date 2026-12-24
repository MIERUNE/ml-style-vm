use super::*;

#[kani::proof]
#[kani::unwind(4)]
fn bucket_comparisons() {
    let n: f64 = kani::any();
    kani::assume(n.is_finite());
    let op: CmpOp = kani::any();
    let (first, second) = Ranges::cuts(op, n);
    let x: f64 = kani::any();
    let y: f64 = kani::any();
    // The leading -infinity cut separates NaNs. Extra cuts from other tests
    // can only refine these buckets.
    let starts = [f64::NEG_INFINITY, first, second.unwrap_or_default()];
    let starts = &starts[..if second.is_some() { 3 } else { 2 }];
    let bucket = Ranges::bucket(starts, x);
    assert_eq!(bucket == 0, x.is_nan());
    if bucket == Ranges::bucket(starts, y) {
        assert_eq!(CmpOp::test_tag(op as u8, x, n), CmpOp::test_tag(op as u8, y, n));
    }
}

#[kani::proof]
fn comparison_encoding_roundtrip() {
    let slot: u8 = kani::any();
    kani::assume(slot < 32);
    let op: CmpOp = kani::any();
    let packed = pack_cmp(slot, op);
    assert_eq!(unpack_cmp(packed), Some((slot, op)));

    // The fast path only sees instructions accepted by the verifier.
    let byte: u8 = kani::any();
    let (slot, tag) = unpack_cmp_fast(byte);
    assert_eq!(slot, byte & 31);
    assert_eq!(tag, byte >> 5);
    assert_eq!(unpack_cmp(byte).is_some(), tag < 6);
    if let Some(pair) = unpack_cmp(byte) {
        assert_eq!((slot, tag), (pair.0, pair.1 as u8));
        assert_eq!(pack_cmp(pair.0, pair.1), byte);
    }
    let (index, tag) = unpack_equal(byte);
    assert_eq!(pack_equal(index, tag), byte);
}

// Two comparisons generate at most four cuts. Verify each insertion
// separately, starting from any sorted prefix of up to three cuts.
#[kani::proof]
#[kani::unwind(5)]
fn insert_range_cut() {
    let mut cuts = Vec::with_capacity(4);
    let len: usize = kani::any();
    kani::assume(len <= 3);
    for _ in 0..len {
        let v: f64 = kani::any();
        kani::assume(v > cuts.last().copied().unwrap_or(f64::NEG_INFINITY));
        cuts.push(v);
    }
    let x: f64 = kani::any();
    kani::assume(x > f64::NEG_INFINITY);
    let duplicate = cuts.contains(&x);
    let y: f64 = kani::any();
    let present = cuts.contains(&y);
    Ranges::insert_cut(&mut cuts, x).unwrap();
    assert_eq!(cuts.len(), len + usize::from(!duplicate));
    assert!(cuts.windows(2).all(|w| w[0] < w[1]));
    assert_eq!(cuts.contains(&y), present || x == y);
}

// If the bucket representative preserves the side of every cut, each
// constituent comparison is preserved by bucket_comparisons.
#[kani::proof]
#[kani::unwind(6)]
fn multiple_cut_lookup() {
    let mut starts = [f64::NEG_INFINITY; 5];
    let len: usize = kani::any();
    kani::assume((2..=5).contains(&len));
    for i in 1..len {
        starts[i] = kani::any();
        kani::assume(starts[i - 1] < starts[i]);
    }
    let starts = &starts[..len];
    let x: f64 = kani::any();
    let bucket = Ranges::bucket(starts, x);
    assert_eq!(bucket == 0, x.is_nan());
    let representative = if bucket == 0 { f64::NAN } else { starts[bucket - 1] };
    let i: usize = kani::any();
    kani::assume(i < len);
    assert_eq!(starts[i] <= x, starts[i] <= representative);
}
