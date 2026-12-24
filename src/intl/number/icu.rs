//! ICU data stays behind the number-format expression and out of the public API.
use super::{NumberFormatOptions, append_unit};
use alloc::string::{String, ToString};
use fixed_decimal::{Decimal, Sign, SignedRoundingMode, UnsignedRoundingMode};
use icu_decimal::DecimalFormatter;
use icu_experimental::{
    dimension::{
        currency::formatter::CurrencyFormatter, percent::formatter::PercentFormatter,
        units::categorized_formatter::CategorizedFormatter,
    },
    measure::category::{Duration, Length, Mass, Volume},
};
use icu_locale::Locale;

enum Formatter {
    Decimal(DecimalFormatter),
    Currency(DecimalFormatter, Currency),
    Percent(PercentFormatter<DecimalFormatter>),
    Duration(CategorizedFormatter<Duration>),
    Length(CategorizedFormatter<Length>),
    Mass(CategorizedFormatter<Mass>),
    Volume(CategorizedFormatter<Volume>),
}

// ICU4X currency rendering always applies the currency's own precision. Capture
// the positive and negative patterns once so a style can override that precision.
// Use the locale's zero digit, including for non-Latin numbering systems.
struct Currency {
    patterns: [(String, String); 2],
    digits: usize,
}

impl Currency {
    fn new(locale: &Locale, decimal: &DecimalFormatter, code: &str) -> Option<Self> {
        let formatter =
            CurrencyFormatter::try_new_symbol(locale.into(), code.parse().ok()?, Default::default()).ok()?;
        let zero = Decimal::from(0);
        let digit = decimal.format(&zero).to_string();
        let pattern = |sign| {
            let sample = formatter.format_fixed_decimal(&zero.clone().with_sign(sign)).to_string();
            let start = sample.find(&digit)?;
            let end = sample.rfind(&digit)? + digit.len();
            let precision = sample[start..end].matches(&digit).count().checked_sub(1)?;
            Some(((sample[..start].into(), sample[end..].into()), precision))
        };
        let (positive, digits) = pattern(Sign::None)?;
        let (negative, _) = pattern(Sign::Negative)?;
        Some(Self { patterns: [positive, negative], digits })
    }
}

impl Formatter {
    fn new(tag: &str, options: &NumberFormatOptions) -> Option<Self> {
        let locale = crate::intl::locale(tag)?;
        let decimal = || DecimalFormatter::try_new((&locale).into(), Default::default()).ok();
        if let Some(code) = options.currency {
            let decimal = decimal()?;
            let currency = Currency::new(&locale, &decimal, code)?;
            return Some(Self::Currency(decimal, currency));
        }
        let prefs = (&locale).into();
        let opts = Default::default();
        let unit = options.unit.unwrap_or_default();
        let specialized = match unit {
            "percent" => PercentFormatter::try_new((&locale).into(), Default::default()).ok().map(Self::Percent),
            "meter" => CategorizedFormatter::try_new_core(prefs, Length::meter(), opts).ok().map(Self::Length),
            "liter" => CategorizedFormatter::try_new_core(prefs, Volume::liter(), opts).ok().map(Self::Volume),
            "gram" | "kilogram" => {
                let measure = if unit == "gram" { Mass::gram() } else { Mass::kilogram() };
                CategorizedFormatter::try_new_core(prefs, measure, opts).ok().map(Self::Mass)
            }
            _ => {
                let duration = match unit {
                    "year" => Duration::year(),
                    "month" => Duration::month(),
                    "week" => Duration::week(),
                    "day" => Duration::day(),
                    "hour" => Duration::hour(),
                    "minute" => Duration::minute(),
                    "second" => Duration::second(),
                    "millisecond" => Duration::millisecond(),
                    "microsecond" => Duration::microsecond(),
                    "nanosecond" => Duration::nanosecond(),
                    _ => return Some(Self::Decimal(decimal()?)),
                };
                // Week, month and year patterns live in the outlier dataset.
                CategorizedFormatter::try_new_outlier(prefs, duration, opts).ok().map(Self::Duration)
            }
        };
        specialized.or_else(|| decimal().map(Self::Decimal))
    }

    fn format(&self, number: f64, options: &NumberFormatOptions) -> Option<String> {
        let bounds = match self {
            Self::Currency(_, c) => (c.digits, c.digits),
            _ => (0, 3),
        };
        let (min, max) = options.fraction_bounds(bounds.0, bounds.1);
        // As in the default backend, round the shortest decimal representation,
        // not the binary approximation. Preserve the sign when rounding to zero.
        let mut value = Decimal::try_from_str(&number.to_string()).ok()?;
        value.round_with_mode(-(max as i16), SignedRoundingMode::Unsigned(UnsignedRoundingMode::HalfExpand));
        value.trim_end();
        value.pad_end(-(min as i16));
        Some(match self {
            Self::Decimal(f) => {
                let mut text = f.format(&value).to_string();
                if let Some(unit) = options.unit {
                    append_unit(&mut text, unit);
                }
                text
            }
            Self::Currency(f, c) => {
                let (prefix, suffix) = &c.patterns[usize::from(number.is_sign_negative())];
                value.set_sign(Sign::None);
                format!("{prefix}{}{suffix}", f.format(&value))
            }
            Self::Percent(f) => f.format(&value).to_string(),
            Self::Duration(f) => f.format_fixed_decimal(&value).to_string(),
            Self::Length(f) => f.format_fixed_decimal(&value).to_string(),
            Self::Mass(f) => f.format_fixed_decimal(&value).to_string(),
            Self::Volume(f) => f.format_fixed_decimal(&value).to_string(),
        })
    }
}

pub(super) fn format(tag: &str, number: f64, options: &NumberFormatOptions) -> Option<String> {
    #[cfg(not(feature = "std"))]
    return Formatter::new(tag, options)?.format(number, options);

    #[cfg(feature = "std")]
    {
        struct Cached {
            locale: String,
            currency: Option<String>,
            unit: Option<String>,
            formatter: Formatter,
        }
        // A bilingual label can alternate two formatters on every feature.
        // Bound retention even when the locale comes from arbitrary properties.
        std::thread_local! {
            static CACHE: core::cell::RefCell<[Option<Cached>; 2]> = const { core::cell::RefCell::new([None, None]) };
        }
        CACHE.with(|cell| {
            let mut entries = cell.borrow_mut();
            for cached in entries.iter().flatten() {
                if cached.locale == tag
                    && cached.currency.as_deref() == options.currency
                    && cached.unit.as_deref() == options.unit
                {
                    return cached.formatter.format(number, options);
                }
            }
            let formatter = Formatter::new(tag, options)?;
            let text = formatter.format(number, options);
            if tag.len() <= 255 {
                entries[1] = entries[0].take();
                entries[0] = Some(Cached {
                    locale: tag.into(),
                    currency: options.currency.map(String::from),
                    unit: options.unit.map(String::from),
                    formatter,
                });
            }
            text
        })
    }
}
