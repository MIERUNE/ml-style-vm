//! Development builds can change field types without changing the package
//! version. Fingerprint the complete source of each codec and its data types.
//! Ignore CRLF differences between checkouts. Bump ARCHIVE_VERSION for
//! incompatible changes, including changes to semantics outside these files.
const fn hash(mut h: u64, bytes: &[u8]) -> u64 {
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] != b'\r' {
            h = (h ^ bytes[i] as u64).wrapping_mul(0x100000001b3);
        }
        i += 1;
    }
    h
}

// Evaluate each file separately to keep const evaluation bounded.
macro_rules! schema {
    ($($path:literal),+ $(,)?) => {{
        let mut h = 0xcbf29ce484222325;
        $(
            let fingerprint = const { hash(0xcbf29ce484222325, include_bytes!($path)) };
            h = hash(h, &fingerprint.to_le_bytes());
        )+
        h
    }};
}
// Constant folding can turn a single bit of rounding into a different branch.
pub(super) const SCHEMA: u64 =
    for_backend(cfg!(feature = "std"), cfg!(feature = "intl-collator"), cfg!(feature = "intl-number"));

pub(super) const fn for_backend(std: bool, collator: bool, number: bool) -> u64 {
    let source = if collator { hash(SOURCE, b"icu4x-2.4") } else { SOURCE };
    // Constant number-format labels can be folded into archived strings.
    let source = if number { hash(source, b"icu-decimal-2.4/experimental-0.7") } else { source };
    hash(source, if std { b"std" } else { b"libm" })
}

const SOURCE: u64 = schema!(
    "codec.rs",
    "mod.rs",
    "../color/mod.rs",
    "../compiler/bytecode.rs",
    "../compiler/color_match.rs",
    "../compiler/function.rs",
    "../compiler/fused/plan.rs",
    "../compiler/fused.rs",
    "../compiler/input.rs",
    "../compiler/ir.rs",
    "../compiler/label.rs",
    "../compiler/label/sections.rs",
    "../compiler/mod.rs",
    "../compound.rs",
    "../convert.rs",
    "../dependencies.rs",
    "../expr/interpolation.rs",
    "../expr/lookup.rs",
    "../expr/mod.rs",
    "../function.rs",
    "../geometry/mod.rs",
    "../global_state.rs",
    "../intl/mod.rs",
    "../intl/collator.rs",
    "../intl/collator/icu.rs",
    "../intl/number.rs",
    "../intl/number/icu.rs",
    "../lib.rs",
    "../math.rs",
    "../property.rs",
    "../source/geojson.rs",
    "../source/mod.rs",
    "../source/tiled.rs",
    "../spec.rs",
    "../style/mod.rs",
    "../style/properties.rs",
    "../style/root.rs",
    "../types.rs",
    "../value/mod.rs",
    "../value/object.rs",
    "../keys.rs",
);
