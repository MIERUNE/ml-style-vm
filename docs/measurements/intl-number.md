---
type: Measurement
title: "Optional ICU4X number formatting"
status: stable
---

# Optional ICU4X number formatting

Measured on macOS arm64 with Rust 1.100.1, ICU4X decimal 2.4.0, experimental 0.7.0 and fixed_decimal 0.7.3. The [usage guide](../usage.md#locale-sensitive-numbers) describes feature selection. These are style evaluation and executable measurements. Renderer time and download size depend on the host.

## Compatibility

The [JavaScript driver](intl-number.mjs) runs 32 expressions in 20 locales against `@maplibre/maplibre-gl-style-spec` 27.7.0 on Node 26.13.0 with ICU 78.3. The sample includes negative rounding, currency precision overrides, a lowercase currency code, a syntactically valid unknown currency and an unknown locale. The comparison requires exact strings including spaces and direction marks.

| Kind | Cases | Default matches | `intl-number` matches | Previously matching cases lost |
| --- | ---: | ---: | ---: | ---: |
| Decimal | 80 | 43 | 80 | 0 |
| Currency | 200 | 66 | 186 | 0 |
| Unit | 360 | 93 | 331 | 0 |
| Total | 640 | 202 | 597 | 0 |

The 43 remaining differences include currency symbol selection and unit suffixes. Three units with fallback suffixes (`kilometer`, `kilometer-per-hour`, `celsius`) account for 26 differences. See [remaining locale differences](../issues/intl.md). This sample does not establish equivalence across all locales or inputs.

## Dynamic expression cost

The [native probe](intl-number.rs) reads the number and locale from feature properties. Times are median nanoseconds per evaluation over seven rounds of 50,000 calls, excluding compilation and feature construction. The two-locale case alternates German and French. Cycling through German, French and Spanish exceeds the two-entry per-thread cache and includes formatter construction on each call. The default build ignores the locale after validation.

| Expression | Default, one locale | `intl-number`, one | `intl-number`, two | `intl-number`, three |
| --- | ---: | ---: | ---: | ---: |
| Decimal | 168 | 241 | 255 | 640 |
| EUR | 166 | 312 | 312 | 2,109 |
| Hour | 209 | 275 | 305 | 1,290 |

Run from the repository root with `ML_STYLE_SPEC` pointing to the installed style-spec package directory.

```sh
probe=$(mktemp -d)
cargo init --quiet --name rc-number-check --bin "$probe"
cp docs/measurements/intl-number.rs "$probe/src/main.rs"
printf 'ml-style-vm = { path = "%s" }\nserde_json = "1"\n' "$PWD" >> "$probe/Cargo.toml"
cargo build --release --manifest-path "$probe/Cargo.toml"
cp "$probe/target/release/rc-number-check" "$probe/default"
cargo build --release --manifest-path "$probe/Cargo.toml" --features ml-style-vm/intl-number
node docs/measurements/intl-number.mjs "$ML_STYLE_SPEC" "$probe/default" "$probe/target/release/rc-number-check"
```

## Binary size

Bytes for the release `styles` benchmark. The default build excludes ICU4X. Adding `intl-number` to the candidate adds 155,010 bytes of compressed Wasm. The combined `intl` feature also includes [collation data](intl-collator.md).

| Build | Native | Wasm | Wasm gzip |
| --- | ---: | ---: | ---: |
| 53de8fe, default | 2,252,240 | 1,776,060 | 626,105 |
| Candidate, default | 2,252,256 | 1,776,073 | 626,253 |
| Candidate, `intl-number` | 2,685,728 | 2,212,728 | 781,263 |
| Candidate, `intl` | 3,912,768 | 3,450,396 | 1,205,415 |

Use a fresh target directory per configuration. Repeat both builds with `--features intl-number` and `--features intl` on the candidate.

```sh
dir=$(mktemp -d)
RUSTFLAGS="-C target-feature=-simd128" cargo build --release --locked --target wasm32-unknown-unknown --target-dir "$dir" --bench styles
wasm=$(find "$dir" -type f -name 'styles-*.wasm' | head -1)
wc -c "$wasm"
gzip -n -4 -c "$wasm" | wc -c
cargo build --release --locked --target-dir "$dir" --bench styles
find "$dir/release" -type f -name 'styles-*' ! -name '*.d' -exec wc -c {} \;
```
