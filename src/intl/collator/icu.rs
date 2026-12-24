use super::Collator;
use alloc::string::String;
use core::cmp::Ordering;
use icu_collator::{
    CollatorBorrowed,
    options::{CaseLevel, CollatorOptions, Strength},
};
use icu_locale::{Locale, LocaleExpander};

fn locale(settings: &Collator) -> Option<Locale> {
    let tag = settings.locale.as_deref()?;
    crate::intl::locale(tag)
}

pub(super) fn resolved(settings: &Collator) -> String {
    let Some(mut locale) = locale(settings) else { return "en-US".into() };
    LocaleExpander::new_common().minimize(&mut locale.id);
    locale.id.to_string()
}

fn build(settings: &Collator) -> Option<CollatorBorrowed<'static>> {
    let mut locale = locale(settings).unwrap_or(icu_locale::locale!("en-US"));
    // Compiled ICU4X data lacks search collation. Phonebook ordering
    // gives German umlauts their search expansions (e.g. ä = ae).
    if settings.locale_parts().0.eq_ignore_ascii_case("de") {
        locale = "de-u-co-phonebk".parse().ok()?;
    }
    let mut options = CollatorOptions::default();
    options.strength = Some(match (settings.case_sensitive, settings.diacritic_sensitive) {
        (_, false) => Strength::Primary,
        (false, true) => Strength::Secondary,
        // Japanese sorting distinguishes kana at the fourth level.
        // Intl search distinguishes them at variant sensitivity.
        (true, true) if locale.id.language.as_str() == "ja" => Strength::Quaternary,
        (true, true) => Strength::Tertiary,
    });
    if settings.case_sensitive && !settings.diacritic_sensitive {
        options.case_level = Some(CaseLevel::On);
    }
    icu_collator::Collator::try_new(locale.into(), options).ok()
}

pub(super) fn compare(settings: &Collator, left: &str, right: &str) -> Option<Ordering> {
    #[cfg(not(feature = "std"))]
    return Some(build(settings)?.compare(left, right));

    // Keep one prepared collator per worker. Dynamic expressions may
    // change any option between features, even within a single scan.
    #[cfg(feature = "std")]
    {
        use core::cell::RefCell;
        std::thread_local! {
            static LAST: RefCell<Option<(Collator, CollatorBorrowed<'static>)>> = const { RefCell::new(None) };
        }
        LAST.with(|slot| {
            let mut last = slot.borrow_mut();
            if let Some((key, collator)) = &*last
                && key.locale == settings.locale
                && key.case_sensitive == settings.case_sensitive
                && key.diacritic_sensitive == settings.diacritic_sensitive
            {
                return Some(collator.compare(left, right));
            }
            let collator = build(settings)?;
            let result = collator.compare(left, right);
            // Avoid retaining arbitrarily large feature strings in TLS.
            if settings.locale.as_ref().is_none_or(|tag| tag.len() <= 255) {
                *last = Some((settings.clone(), collator));
            }
            Some(result)
        })
    }
}
