#[cfg(feature = "intl-number")]
mod icu;

use crate::math;
use alloc::string::String;
use alloc::string::ToString;
use alloc::vec::Vec;

/// Formatting parameters accepted by `number-format`. Currency takes
/// precedence over the unit.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
#[non_exhaustive]
pub struct NumberFormatOptions<'a> {
    /// ISO 4217 currency code.
    pub currency: Option<&'a str>,
    /// Sanctioned unit identifier, ignored when a currency is set.
    pub unit: Option<&'a str>,
    /// Minimum number of fraction digits.
    pub min_fraction_digits: Option<f64>,
    /// Maximum number of fraction digits.
    pub max_fraction_digits: Option<f64>,
}

// Expression evaluation rejects out-of-range precision. Direct callers use
// the same limit to keep zero padding bounded.
const MAX_FRACTION_DIGITS: usize = 100;

// Check the language identifier and extension boundaries without shipping
// locale data. Unknown but structurally valid languages may fall back to US.
fn valid_locale(tag: &str) -> bool {
    let mut parts = tag.split('-').peekable();
    let alpha = |s: &str| s.bytes().all(|b| b.is_ascii_alphabetic());
    let lang = parts.next().unwrap();
    if !matches!(lang.len(), 2 | 3 | 5..=8) || !alpha(lang) {
        return false;
    }
    parts.next_if(|p| p.len() == 4 && alpha(p));
    parts.next_if(|p| (p.len() == 2 && alpha(p)) || (p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit())));
    let mut extensions = 0u64;
    let mut variants = crate::hash::HashSet::default();
    let mut needs_value = false;
    let mut private = false;
    for part in parts {
        if !(1..=8).contains(&part.len()) || !part.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return false;
        }
        if part.len() == 1 && !private {
            // ASCII digits and uppercase letters span 43 positions.
            let key = part.as_bytes()[0].to_ascii_uppercase();
            let bit = 1u64 << (key - b'0');
            if needs_value || extensions & bit != 0 {
                return false;
            }
            extensions |= bit;
            private = key == b'X';
            needs_value = true;
        } else if extensions == 0 {
            if !(part.len() >= 5 || (part.len() == 4 && part.as_bytes()[0].is_ascii_digit()))
                || !variants.insert(part.to_ascii_lowercase())
            {
                return false;
            }
        } else {
            needs_value = false;
        }
    }
    !needs_value
}

// Short en-US forms for Intl.supportedValuesOf("unit") in Node 26.
// Use the same table for option validation and formatting.
fn unit_symbol(unit: &str) -> Option<&'static str> {
    Some(match unit {
        "acre" => "ac",
        "bit" => "bit",
        "byte" => "byte",
        "celsius" => "°C",
        "centimeter" => "cm",
        "day" => "day",
        "degree" => "deg",
        "fahrenheit" => "°F",
        "fluid-ounce" => "fl oz",
        "foot" => "ft",
        "gallon" => "gal",
        "gigabit" => "Gb",
        "gigabyte" => "GB",
        "gram" => "g",
        "hectare" => "ha",
        "hour" => "hr",
        "inch" => "in",
        "kilobit" => "kb",
        "kilobyte" => "kB",
        "kilogram" => "kg",
        "kilometer" => "km",
        "liter" => "L",
        "megabit" => "Mb",
        "megabyte" => "MB",
        "meter" => "m",
        "microsecond" => "μs",
        "mile" => "mi",
        "mile-scandinavian" => "smi",
        "milliliter" => "mL",
        "millimeter" => "mm",
        "millisecond" => "ms",
        "minute" => "min",
        "month" => "mth",
        "nanosecond" => "ns",
        "ounce" => "oz",
        "percent" => "%",
        "petabyte" => "PB",
        "pound" => "lb",
        "second" => "sec",
        "stone" => "st",
        "terabit" => "Tb",
        "terabyte" => "TB",
        "week" => "wk",
        "yard" => "yd",
        "year" => "yr",
        _ => return None,
    })
}

fn valid_unit(unit: &str) -> bool {
    match unit.split_once("-per-") {
        Some((a, b)) => unit_symbol(a).is_some() && unit_symbol(b).is_some(),
        None => unit_symbol(unit).is_some(),
    }
}

impl NumberFormatOptions<'_> {
    pub(crate) fn format(&self, number: f64, locale: Option<&str>) -> String {
        #[cfg(feature = "intl-number")]
        if let Some(tag) = locale
            && number.is_finite()
            && !tag.eq_ignore_ascii_case("en-US")
            && let Some(text) = icu::format(tag, number, self)
        {
            return text;
        }
        #[cfg(not(feature = "intl-number"))]
        let _ = locale;
        format_number(number, self)
    }

    pub(crate) fn validate(&self, locale: Option<&str>) -> Result<(), String> {
        if let Some(tag) = locale
            && !valid_locale(tag)
        {
            return Err(format!("Invalid language tag: {tag}"));
        }
        if let Some(code) = self.currency
            && (code.len() != 3 || !code.bytes().all(|b| b.is_ascii_alphabetic()))
        {
            return Err(format!("Invalid currency code : {code}"));
        }
        if let Some(unit) = self.unit
            && !valid_unit(unit)
        {
            return Err(format!("Invalid unit argument for Intl.NumberFormat() '{unit}'"));
        }
        let (min, max) = (self.min_fraction_digits, self.max_fraction_digits);
        for (name, digits) in [("min-fraction-digits", min), ("max-fraction-digits", max)] {
            if let Some(value) = digits
                && !(0.0..=MAX_FRACTION_DIGITS as f64).contains(&value)
            {
                return Err(format!(
                    "'number-format' option '{name}' must be between 0 and {MAX_FRACTION_DIGITS}, but received {}.",
                    crate::value::js_number_to_string(value)
                ));
            }
        }
        if let (Some(min), Some(max)) = (min, max)
            && math::floor(min) > math::floor(max)
        {
            return Err(format!(
                "'number-format' option 'min-fraction-digits' ({min}) cannot exceed 'max-fraction-digits' ({max})."
            ));
        }
        Ok(())
    }

    fn fraction_bounds(&self, default_min: usize, default_max: usize) -> (usize, usize) {
        let bounded = |value: f64| (value as usize).min(MAX_FRACTION_DIGITS);
        let max = self.max_fraction_digits.map_or(default_max, bounded);
        // An explicit maximum may reduce the currency's usual precision.
        let min = self.min_fraction_digits.map_or(default_min.min(max), bounded);
        (min, max.max(min))
    }
}

/// Format a label with US digit grouping and decimal rounding. Units label
/// the supplied magnitude without scaling it, including percentages.
///
/// Zero is a valid digit limit. This function clamps precision to 0–100 and
/// raises a conflicting maximum to the minimum. Expressions report an error
/// for conflicting or out-of-range limits.
pub fn format_number(number: f64, options: &NumberFormatOptions) -> String {
    if number.is_nan() {
        return "NaN".into();
    }
    let mut out = String::with_capacity(32);
    if number.is_sign_negative() {
        out.push('-');
    }
    let (default_min, default_max) = match options.currency {
        Some(code) => {
            let digits = append_currency(&mut out, code);
            (digits, digits)
        }
        None => (0, 3),
    };
    if number.is_infinite() {
        out.push('∞');
    } else {
        let (min, max) = options.fraction_bounds(default_min, default_max);
        append_decimal(&mut out, number.abs(), min, max);
    }
    if options.currency.is_none()
        && let Some(unit) = options.unit
    {
        append_unit(&mut out, unit);
    }
    out
}

// Append the prefix and return the currency's default fraction digit count.
fn append_currency(out: &mut String, code: &str) -> usize {
    // en-US currency symbols and fraction digits from Intl.NumberFormat
    // (ICU 78.3, CLDR 48). Only exceptions to the ISO code and two digits
    // need entries. Normalize on the stack, including dynamic currency codes.
    // Non-three-byte inputs take the same fallback as unknown codes.
    let mut bytes: [u8; 3] = code.as_bytes().try_into().unwrap_or_default();
    bytes.make_ascii_uppercase();
    let symbol = match &bytes {
        b"USD" => "$",
        b"EUR" => "€",
        b"JPY" => "¥",
        b"GBP" => "£",
        b"AUD" => "A$",
        b"BRL" => "R$",
        b"CAD" => "CA$",
        b"CNY" => "CN¥",
        b"HKD" => "HK$",
        b"ILS" => "₪",
        b"INR" => "₹",
        b"KRW" => "₩",
        b"MXN" => "MX$",
        b"NZD" => "NZ$",
        b"PHP" => "₱",
        b"TWD" => "NT$",
        b"VND" => "₫",
        b"XAF" => "FCFA\u{a0}",
        b"XCD" => "EC$",
        b"XCG" => "Cg.\u{a0}",
        b"XOF" => "F\u{202f}CFA\u{a0}",
        b"XPF" => "CFPF\u{a0}",
        b"XXX" => "¤",
        _ => {
            out.extend(code.chars().map(|ch| ch.to_ascii_uppercase()));
            "\u{a0}"
        }
    };
    out.push_str(symbol);
    match &bytes {
        b"AFN" | b"ALL" | b"BIF" | b"CLP" | b"COP" | b"DJF" | b"GNF" | b"HUF" | b"IDR" | b"IQD" | b"IRR" | b"ISK"
        | b"JPY" | b"KMF" | b"KPW" | b"KRW" | b"LAK" | b"LBP" | b"MGA" | b"MMK" | b"PKR" | b"PYG" | b"RWF" | b"SLL"
        | b"SOS" | b"SYP" | b"UGX" | b"VND" | b"VUV" | b"XAF" | b"XOF" | b"XPF" | b"YER" => 0,
        b"BHD" | b"JOD" | b"KWD" | b"LYD" | b"OMR" | b"TND" => 3,
        b"CLF" | b"UYW" => 4,
        _ => 2,
    }
}

fn append_unit(out: &mut String, unit: &str) {
    let (numerator, denominator) = unit.split_once("-per-").map_or((unit, None), |(a, b)| (a, Some(b)));
    let symbol = match unit {
        "mile-per-hour" => "mph",
        "mile-per-gallon" => "mpg",
        _ => unit_symbol(numerator).unwrap_or(numerator),
    };
    // English plurals depend on the displayed precision, including trailing zeros.
    let plural = matches!(numerator, "day" | "month" | "week" | "year") && out != "1" && out != "-1";
    if !matches!(numerator, "percent" | "celsius" | "fahrenheit") {
        out.push(' ');
    }
    out.push_str(symbol);
    if plural {
        out.push('s');
    }
    if let Some(per) = denominator
        && numerator != "percent"
        && !matches!(unit, "mile-per-hour" | "mile-per-gallon")
    {
        out.push('/');
        out.push_str(match per {
            "day" => "d",
            "gallon" => "gal US",
            "hour" => "h",
            "month" => "m",
            "second" => "s",
            "week" => "w",
            "year" => "y",
            _ => unit_symbol(per).unwrap_or(per),
        });
    }
}

// Round the shortest decimal spelling so 1.005 becomes 1.01 at two places.
// Return the decimal point's position after any carry into the integer part.
fn round_fraction(digits: &mut Vec<u8>, max: usize) -> usize {
    let Some(point) = digits.iter().position(|&digit| digit == b'.') else { return digits.len() };
    let cutoff = point + 1 + max;
    let Some(&next) = digits.get(cutoff) else { return point };
    digits.truncate(cutoff);
    if next < b'5' {
        return point;
    }
    for digit in digits.iter_mut().rev() {
        match *digit {
            b'.' => continue,
            b'9' => *digit = b'0',
            _ => {
                *digit += 1;
                return point;
            }
        }
    }
    digits.insert(0, b'1');
    point + 1
}

fn append_decimal(out: &mut String, magnitude: f64, min: usize, max: usize) {
    // A finite nonnegative magnitude prints as ASCII digits with an optional point.
    let mut digits = magnitude.to_string().into_bytes();
    let whole = round_fraction(&mut digits, max);
    for (i, &digit) in digits[..whole].iter().enumerate() {
        if i != 0 && (whole - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(char::from(digit));
    }
    let fraction = digits.get(whole + 1..).unwrap_or_default();
    let keep = fraction.iter().rposition(|&d| d != b'0').map_or(0, |i| i + 1);
    if keep != 0 || min != 0 {
        out.push('.');
        out.extend(fraction[..keep].iter().copied().map(char::from));
        out.extend(core::iter::repeat_n('0', min.saturating_sub(keep)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decimal(value: f64, min: Option<f64>, max: Option<f64>) -> String {
        format_number(
            value,
            &NumberFormatOptions { currency: None, unit: None, min_fraction_digits: min, max_fraction_digits: max },
        )
    }

    #[test]
    fn decimal_groups_integer_digits_after_rounding() {
        assert_eq!(decimal(123456.789, None, None), "123,456.789");
        assert_eq!(decimal(-1234.0, None, None), "-1,234");
        assert_eq!(decimal(999999.9999, None, None), "1,000,000");
        assert_eq!(decimal(987654321.234567, Some(2.0), Some(4.0)), "987,654,321.2346");
    }

    #[test]
    fn decimal_rounds_halfway_values_away_from_zero() {
        assert_eq!(decimal(0.5, None, Some(0.0)), "1");
        assert_eq!(decimal(-0.5, None, Some(0.0)), "-1");
        assert_eq!(decimal(1.005, None, Some(2.0)), "1.01");
        assert_eq!(decimal(-1.005, None, Some(2.0)), "-1.01");
        assert_eq!(decimal(0.0001, None, None), "0");
    }

    #[test]
    fn minimum_precision_pads_while_maximum_only_limits_digits() {
        assert_eq!(decimal(987654321.234567, Some(15.0), Some(20.0)), "987,654,321.234567000000000");
        assert_eq!(decimal(1.5, None, Some(f64::INFINITY)), "1.5");
        assert_eq!(decimal(1.5, Some(4.0), None), "1.5000");
    }

    #[test]
    fn currency_symbols_and_minor_units() {
        for (currency, expected) in [
            ("krw", "-₩1,235"),
            ("CNY", "-CN¥1,234.57"),
            ("XOF", "-F\u{202f}CFA\u{a0}1,235"),
            ("kWd", "-KWD\u{a0}1,234.568"),
            ("CLF", "-CLF\u{a0}1,234.5678"),
            ("zzz", "-ZZZ\u{a0}1,234.57"),
        ] {
            let mut options = NumberFormatOptions {
                currency: Some(currency),
                unit: None,
                min_fraction_digits: None,
                max_fraction_digits: None,
            };
            assert_eq!(format_number(-1234.5678, &options), expected);
            options.max_fraction_digits = Some(1.);
            options.min_fraction_digits = Some(1.);
            assert!(format_number(-1234.5678, &options).ends_with("1,234.6"));
        }
    }

    #[test]
    fn short_unit_labels() {
        for (unit, number, expected) in [
            ("kilometer-per-hour", 12.5, "12.5 km/h"),
            ("meter-per-second", 1., "1 m/s"),
            ("mile-per-hour", 60., "60 mph"),
            ("mile-per-gallon", 28., "28 mpg"),
            ("celsius-per-hour", 2., "2°C/h"),
            ("day-per-week", -1., "-1 day/w"),
            ("week", 2., "2 wks"),
            ("year", 1.0001, "1 yr"),
            ("millisecond", 10., "10 ms"),
        ] {
            let opts = NumberFormatOptions {
                unit: Some(unit),
                currency: None,
                min_fraction_digits: None,
                max_fraction_digits: None,
            };
            assert!(valid_unit(unit));
            assert_eq!(format_number(number, &opts), expected);
        }
    }

    #[test]
    fn decimal_carry_and_affix_precedence() {
        let mut options = NumberFormatOptions {
            currency: Some("usd"),
            unit: Some("mile"),
            min_fraction_digits: None,
            max_fraction_digits: None,
        };
        assert_eq!(format_number(-999.995, &options), "-$1,000.00");
        options.currency = Some("krw");
        assert_eq!(format_number(9.5, &options), "₩10");
        options.currency = None;
        assert_eq!(format_number(12.5, &options), "12.5 mi");
        options.unit = Some("percent");
        assert_eq!(format_number(0.125, &options), "0.125%");
        assert_eq!(format_number(f64::NEG_INFINITY, &options), "-∞%");
        assert_eq!(format_number(f64::NAN, &options), "NaN");
    }

    #[test]
    fn currency_precision_distinguishes_absent_options_from_expressions_returning_zero() {
        use crate::{EvalContext, compile_expression};
        use serde_json::json;

        for (value, options, expected) in [
            (-0.0, json!({"currency":"USD"}), "-$0.00"),
            (1.65, json!({"currency":"USD","max-fraction-digits":1}), "$1.7"),
            (1.65, json!({"currency":"USD","max-fraction-digits":0}), "$2"),
            (1.65, json!({"currency":"USD","max-fraction-digits":["literal",0]}), "$2"),
            (1.0, json!({"currency":"USD","min-fraction-digits":0}), "$1"),
            (1.0, json!({"currency":"USD","min-fraction-digits":["literal",0]}), "$1"),
            (1.0, json!({"currency":"USD","min-fraction-digits":3}), "$1.000"),
        ] {
            let input = json!(["number-format", value, options]);
            let expr = compile_expression(&input, &json!({"type":"string"}), None).unwrap();
            let formatted = expr.try_evaluate(&EvalContext::default()).unwrap();
            assert_eq!(formatted.as_str(), Some(expected), "{input}");
        }
    }

    #[test]
    fn conflicting_precision_is_reported_for_constant_and_dynamic_options() {
        use crate::{EvalContext, Globals, compile_expression};
        use serde_json::json;

        let input = |max| json!(["number-format", 1.65, {"min-fraction-digits":2, "max-fraction-digits":max}]);
        let spec = json!({"type":"string"});
        let errors = compile_expression(&input(json!(1)), &spec, None).unwrap_err();
        assert!(errors[0].message.contains("min-fraction-digits") && errors[0].message.contains("max-fraction-digits"));
        let expr = compile_expression(&input(json!(["zoom"])), &spec, None).unwrap();
        let mut ctx = EvalContext {
            environment: crate::Environment::new(Globals { zoom: 1., ..Default::default() }),
            ..Default::default()
        };
        let error = expr.try_evaluate(&ctx).unwrap_err();
        assert_eq!(error.path, "[2]");
        assert_eq!(error.message, errors[0].message);
        ctx.environment.globals.zoom = 2.;
        assert!(expr.try_evaluate(&ctx).is_ok());
    }

    #[test]
    fn number_format_checks_precision_before_allocating() {
        use crate::{EvalContext, Feature, Properties, Value, compile_expression};
        use serde_json::json;

        let spec = json!({"type":"string"});
        for key in ["min-fraction-digits", "max-fraction-digits"] {
            let input = |digits| json!(["number-format", 1, {(key): digits}]);
            assert!(compile_expression(&input(json!(100)), &spec, None).is_ok());
            assert!(compile_expression(&input(json!(1e30)), &spec, None).is_err());
            let nested = json!(["concat", "value ", input(json!(["get", "digits"]))]);
            let expr = compile_expression(&nested, &spec, None).unwrap();
            let Value::Object(props) = Value::from_json(&json!({"digits":101})) else { unreachable!() };
            let feature = Feature { properties: Properties::Object(props), ..Default::default() };
            let ctx = EvalContext::new(&feature);
            let error = expr.try_evaluate(&ctx).unwrap_err();
            assert_eq!(error.path, "[2][2]");
            assert!(error.message.contains(key) && error.message.contains("101"), "{error:?}");
        }
    }
}
