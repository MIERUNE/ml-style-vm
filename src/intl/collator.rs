use super::nfd::{self, decomposed, is_mark};
use alloc::string::String;
use core::cmp::Ordering;

#[cfg(feature = "intl-collator")]
mod icu;

/// Comparison settings for style expressions. Accents and case break ties
/// between strings that have the same sequence of base letters.
/// The built-in comparison approximates search collation, with tailored
/// weights for German umlauts and the Swedish alphabet. The optional
/// `intl-collator` feature uses ICU4X for locale-sensitive comparison.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Collator {
    /// Whether letter case affects comparison.
    pub case_sensitive: bool,
    /// Whether accents affect comparison.
    pub diacritic_sensitive: bool,
    /// Requested locale for language-specific comparisons.
    pub locale: Option<String>,
}

#[derive(Clone, Copy)]
enum Tailoring {
    German,
    Swedish,
}

impl Tailoring {
    fn for_language(language: &str) -> Option<Self> {
        if language.eq_ignore_ascii_case("de") {
            Some(Self::German)
        } else if language.eq_ignore_ascii_case("sv") {
            Some(Self::Swedish)
        } else {
            None
        }
    }
}

impl Collator {
    /// Sensitivity name used by the JSON representation of a collator.
    pub fn sensitivity(&self) -> &'static str {
        match (self.case_sensitive, self.diacritic_sensitive) {
            (true, true) => "variant",
            (true, false) => "case",
            (false, true) => "accent",
            (false, false) => "base",
        }
    }

    fn locale_parts(&self) -> (&str, &str) {
        let mut parts = self.locale.as_deref().unwrap_or_default().split(['-', '_']);
        (parts.next().unwrap_or_default(), parts.next().unwrap_or_default())
    }

    /// Return the supported language tag, retaining recognized regional variants.
    pub fn resolved_locale(&self) -> String {
        let (language, region) = self.locale_parts();
        #[cfg(feature = "intl-collator")]
        if Tailoring::for_language(language).is_none() && !language.eq_ignore_ascii_case("en") {
            return icu::resolved(self);
        }
        match Tailoring::for_language(language) {
            Some(Tailoring::German) if region.eq_ignore_ascii_case("AT") => "de-AT".into(),
            Some(Tailoring::German) if region.eq_ignore_ascii_case("CH") => "de-CH".into(),
            Some(Tailoring::German) => "de".into(),
            Some(Tailoring::Swedish) if region.eq_ignore_ascii_case("FI") => "sv-FI".into(),
            Some(Tailoring::Swedish) => "sv".into(),
            None if !language.eq_ignore_ascii_case("en") => "en-US".into(),
            None if region.len() == 2 => {
                let mut tag = format!("en-{region}");
                tag[3..].make_ascii_uppercase();
                tag
            }
            None => "en".into(),
        }
    }

    /// Compare base letters first. Only ties need accent and case checks.
    pub fn compare(&self, left: &str, right: &str) -> Ordering {
        if left == right {
            return Ordering::Equal;
        }
        #[cfg(feature = "intl-collator")]
        if let Some(order) = icu::compare(self, left, right) {
            return order;
        }
        if left.is_ascii() && right.is_ascii() {
            let fold = |byte: u8| byte.to_ascii_lowercase();
            let base = left.bytes().map(fold).cmp(right.bytes().map(fold));
            // The base strings match, so any remaining difference is letter
            // case. Lowercase sorts first, the reverse of ASCII byte order.
            return if self.case_sensitive && base.is_eq() { right.cmp(left) } else { base };
        }
        let (language, _) = self.locale_parts();
        let tailoring = Tailoring::for_language(language);
        let base = match tailoring {
            Some(rules) => {
                let weights = |text| tailored_letters(text, rules).map(|(weight, _)| weight);
                weights(left).cmp(weights(right))
            }
            None => compare_lowercase(left, right, false),
        };
        if base != Ordering::Equal {
            return base;
        }
        if self.diacritic_sensitive {
            let accents = compare_lowercase(left, right, true);
            if accents != Ordering::Equal {
                return accents;
            }
        }
        if !self.case_sensitive {
            return Ordering::Equal;
        }
        match tailoring {
            Some(rules) => {
                let cases = |text| tailored_letters(text, rules).map(|(_, upper)| upper);
                cases(left).cmp(cases(right))
            }
            None => {
                // Titlecase letters can share a lowercase form with uppercase
                // letters. Compare both case properties to break that tie.
                let cases =
                    |text| decomposed(text, false).map(|letter| (!letter.is_lowercase(), letter.is_uppercase()));
                cases(left).cmp(cases(right))
            }
        }
    }
}

/// German search compares umlauts as digraphs. Swedish places Å, Ä and Ö
/// after Z as separate letters. Only the presence of a ring or diaeresis
/// matters, so reordering marks within a run cannot change either flag.
fn tailored_letters(text: &str, tailoring: Tailoring) -> impl Iterator<Item = ((char, u8), bool)> + '_ {
    let mut chars = nfd::scalars(text).peekable();
    core::iter::from_fn(move || {
        let letter = chars.find(|c| !is_mark(*c))?;
        let (mut diaeresis, mut ring) = (false, false);
        while let Some(mark) = chars.next_if(|c| is_mark(*c)) {
            diaeresis |= mark == '\u{308}';
            ring |= mark == '\u{30a}';
        }
        Some((letter, diaeresis, ring))
    })
    .flat_map(move |(letter, diaeresis, ring)| {
        let upper = letter.is_uppercase();
        letter.to_lowercase().flat_map(move |lower| {
            let (weight, next) = match (tailoring, lower) {
                (Tailoring::German, 'a' | 'o' | 'u') if diaeresis => ((lower, 0), Some((('e', 0), false))),
                (Tailoring::Swedish, 'a') if ring => (('z', 1), None),
                (Tailoring::Swedish, 'a') if diaeresis => (('z', 2), None),
                (Tailoring::Swedish, 'o') if diaeresis => (('z', 3), None),
                _ => ((lower, 0), None),
            };
            core::iter::once((weight, upper)).chain(next)
        })
    })
}

fn compare_lowercase(a: &str, b: &str, accents: bool) -> Ordering {
    let left = decomposed(a, accents);
    let right = decomposed(b, accents);
    // Lowercasing Greek capital sigma depends on surrounding letters.
    if a.contains('Σ') || b.contains('Σ') {
        return left.collect::<String>().to_lowercase().cmp(&right.collect::<String>().to_lowercase());
    }
    left.flat_map(char::to_lowercase).cmp(right.flat_map(char::to_lowercase))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sensitivity_controls_accent_and_case_ties() {
        let c = |cs, ds| Collator { case_sensitive: cs, diacritic_sensitive: ds, locale: None };
        assert_eq!(c(false, false).compare("ä", "A"), Ordering::Equal);
        assert_eq!(c(false, true).compare("ä", "a"), Ordering::Greater);
        assert_eq!(c(true, false).compare("a", "A"), Ordering::Less);
        assert_eq!(c(false, false).compare("a", "B"), Ordering::Less);
        assert_eq!(c(false, false).compare("ΟΣ", "ος"), Ordering::Equal);
    }

    #[test]
    fn canonical_equivalence_and_order_of_tie_breaks() {
        let collator = Collator { case_sensitive: true, diacritic_sensitive: true, locale: None };
        assert_eq!(collator.compare("é", "e\u{301}"), Ordering::Equal);
        assert_eq!(collator.compare("Éa", "eb"), Ordering::Less);
        assert_eq!(collator.compare("é", "E"), Ordering::Greater);
        assert_eq!(collator.compare("aZ", "Ab"), Ordering::Greater);
    }

    #[test]
    fn case_comparison_is_symmetric_for_titlecase_letters() {
        let collator = Collator { case_sensitive: true, diacritic_sensitive: false, locale: None };
        // Uppercase and titlecase DZ both lowercase to the same letter.
        let forward = collator.compare("Ǆ", "ǅ");
        assert_ne!(forward, Ordering::Equal);
        assert_eq!(forward, collator.compare("ǅ", "Ǆ").reverse());
        assert_eq!(collator.compare("ǆ", "ǅ"), Ordering::Less);
    }

    #[test]
    fn search_tailoring_uses_the_locale_and_normalizes_umlauts() {
        let collator =
            |locale: &str| Collator { case_sensitive: false, diacritic_sensitive: false, locale: Some(locale.into()) };
        let german = collator("de-DE");
        assert_eq!(german.resolved_locale(), "de");
        assert_eq!(german.compare("a\u{308}", "ae"), Ordering::Equal);
        assert_eq!(german.compare("ä\u{327}", "a\u{327}\u{308}"), Ordering::Equal);
        assert_eq!(german.compare("Günter", "Gunter"), Ordering::Less);
        let swedish = collator("sv-FI");
        assert_eq!(swedish.compare("å\u{327}", "a\u{327}\u{30a}"), Ordering::Equal);
        assert_eq!(swedish.resolved_locale(), "sv-FI");
        for (left, right) in [("z", "å"), ("å", "ä"), ("ä", "ö")] {
            assert_eq!(swedish.compare(left, right), Ordering::Less);
        }
        assert_eq!(collator("fr").compare("ä", "a"), Ordering::Equal);
    }

    #[test]
    fn region_tags_and_unsupported_languages_resolve_consistently() {
        for (locale, expected) in [
            ("EN_gb", "en-GB"),
            ("en", "en"),
            ("en-Latn", "en"),
            ("ja", if cfg!(feature = "intl-collator") { "ja" } else { "en-US" }),
            ("zz", "en-US"),
            ("DE_at", "de-AT"),
            ("de-ch", "de-CH"),
            ("SV_fi", "sv-FI"),
            ("sv-SE", "sv"),
        ] {
            let collator = Collator { case_sensitive: false, diacritic_sensitive: false, locale: Some(locale.into()) };
            assert_eq!(collator.resolved_locale(), expected);
        }
    }
}

#[cfg(feature = "archive")]
record!(Collator { case_sensitive, diacritic_sensitive, locale });
