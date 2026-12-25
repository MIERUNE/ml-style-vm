//! Locale support for `collator`, `resolved-locale` and `number-format`.
//!
//! The default comparison has German and Swedish tailoring. Enable
//! `intl-collator` for ICU4X locale data. Enable `intl-number` for locale-sensitive
//! formatting of numbers. The default formatter uses US conventions.

mod collator;
mod nfd;
mod number;

pub use collator::Collator;
pub use number::NumberFormatOptions;

// Use the same fallback for unknown languages in labels and comparisons.
#[cfg(any(feature = "intl-number", feature = "intl-collator"))]
fn locale(tag: &str) -> Option<icu_locale::Locale> {
    let locale =
        if tag.contains('_') { tag.replace('_', "-").parse::<icu_locale::Locale>() } else { tag.parse() }.ok()?;
    let mut language = locale.id.clone();
    language.script = None;
    language.region = None;
    if language.language.is_unknown() {
        return None;
    }
    icu_locale::LocaleExpander::new_common().maximize(&mut language);
    language.script.map(|_| locale)
}
