//! Compile as a Wasm example in each revision. See intl-collator.md.
use ml_style_vm::Collator;
use std::hint::black_box;

#[unsafe(no_mangle)]
pub extern "C" fn run(index: usize, calls: usize) -> u32 {
    let (locale, a, b, accents) = [
        ("en", "Main Street", "main street", false),
        ("en", "Café", "Cafe\u{301}", false),
        ("en", "Café", "Cafe\u{301}", true),
        ("de", "München", "Muenchen", false),
        ("sv", "Åmål", "A\u{30a}ma\u{30a}l", true),
        ("ja", "東京都千代田区", "東京都千代田駅", false),
        ("ko", "한글", "한글", true),
        ("en", "a\u{300}\u{327}b", "a\u{327}\u{300}b", true),
    ][index];
    let mut cmp = Collator::default();
    cmp.locale = Some(locale.to_string());
    cmp.diacritic_sensitive = accents;
    let mut total = 0;
    for _ in 0..calls {
        total += black_box(&cmp).compare(black_box(a), black_box(b)) as i8 as i32 + 1;
    }
    total as u32
}

fn main() {}
