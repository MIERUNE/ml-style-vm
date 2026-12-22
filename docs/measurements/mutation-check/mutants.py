M = [
 ("S1-round-sign", "src/compound.rs", "js_round(value.abs()).copysign(value)", "js_round(value)"),
 ("S2-min-signed-zero", "src/value/number.rs", "(a == b && a.is_sign_negative())", "(a == b && b.is_sign_negative())"),
 ("S3-exp-denominator", "src/expr/interpolation.rs", "math::powf(base, pair[1] - pair[0]) - 1.0)", "math::powf(base, pair[1] - pair[0]))"),
 ("S4-match-neg-zero", "src/expr/lookup.rs", "let number = number + 0.0;", "let number = number;"),
 ("S5-to-number-trim", "src/value/number.rs", "let text = input.trim_matches(js_whitespace);", "let text = input;"),
 ("S6-downcase-ascii", "src/compound.rs", "a[0].eval_text(ctx)?.to_lowercase()", "a[0].eval_text(ctx)?.to_ascii_lowercase()"),
 ("T1-tree-rem", "src/compound.rs", "Ok(Value::Number(a[0].eval_number(ctx)? % a[1].eval_number(ctx)?))", "Ok(Value::Number(a[0].eval_number(ctx)?.rem_euclid(a[1].eval_number(ctx)?)))"),
 ("V1-vm-rem", "src/compiler/ir.rs", "Bin::Rem => a % b,", "Bin::Rem => a.rem_euclid(b),"),
 ("V2-vm-min", "src/compiler/ir.rs", "Bin::Min => crate::value::number::js_min(a, b),", "Bin::Min => a.min(b),"),
 ("V3-vm-lerp-order", "src/compiler/bytecode.rs", "acc = from + scratch[i as usize + 1] * (acc - from);", "acc = from * (1.0 - scratch[i as usize + 1]) + acc * scratch[i as usize + 1];"),
 ("P1-geometry-dependency", "src/compound.rs", '"geometry-type" => one(Reads(D::GEOMETRY_TYPE),', '"geometry-type" => one(Reads(D::FEATURE_PROPERTIES),'),
 ("A1-archive-count-unchecked", "src/archive/codec.rs", """        if n > self.bytes.len() {
            return Err(Corrupt);
        }
        self.claim(n.checked_mul(core::mem::size_of::<T>().max(1)).ok_or(Limit)?)?;
""", ""),
]
import sys
if __name__ == "__main__":
    name = sys.argv[1]
    for n, f, a, b in M:
        if n == name:
            s = open(f).read()
            assert s.count(a) == 1, (n, s.count(a))
            open(f, "w").write(s.replace(a, b))
            print(f)
    if name == "CONTROL":
        print("Cargo.toml")
