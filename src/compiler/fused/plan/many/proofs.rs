use super::{MAX_KEYS, PackedFields};

#[kani::proof]
fn packed_key_roundtrip() {
    let values: u32 = kani::any();
    let geometry: bool = kani::any();
    let fields = PackedFields::new(values as usize, geometry);
    let keys: usize = kani::any();
    let slot: usize = kani::any();
    kani::assume(slot < keys && keys <= MAX_KEYS);
    kani::assume(fields.fits(keys));
    let shift = fields.shift(slot);
    let initial = if geometry { kani::any::<u64>() & 3 } else { 0 };
    assert_eq!(fields.index(initial, shift), 0);

    let value: u32 = kani::any();
    if value < values {
        // An arbitrary old word includes any previous value of the same tag.
        let key = fields.replace(kani::any(), shift, value);
        assert_eq!(fields.index(key, shift), value as usize + 1);
    }
}

#[kani::proof]
fn packed_key_noninterference() {
    let values: u32 = kani::any();
    let geometry: bool = kani::any();
    let fields = PackedFields::new(values as usize, geometry);
    let keys: usize = kani::any();
    let slot: usize = kani::any();
    let other: usize = kani::any();
    kani::assume(slot < keys && other < keys && keys <= MAX_KEYS);
    kani::assume(fields.fits(keys));
    let value: u32 = kani::any();
    kani::assume(value < values);
    let old: u64 = kani::any();
    let new = fields.replace(old, fields.shift(slot), value);
    if geometry {
        assert_eq!(new & 3, old & 3);
    }
    if other != slot {
        let shift = fields.shift(other);
        assert_eq!(fields.index(new, shift), fields.index(old, shift));
    }
}
