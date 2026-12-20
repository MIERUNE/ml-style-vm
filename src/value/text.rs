//! Write style values into the caller's buffer. A nested value uses JSON
//! syntax even when its top-level string representation is a plain label.

use super::{Color, FormattedSection, ResolvedImage, Value, number::write_js_number};
use alloc::string::String;
#[cfg(feature = "std")]
use std::io;

struct Text<'a> {
    out: &'a mut String,
    limit: usize,
}

impl Value {
    /// On overflow the buffer can contain a partial result. Callers discard it.
    pub(crate) fn try_append_text(&self, out: &mut String, limit: usize) -> Option<()> {
        let mut text = Text { out, limit };
        match self {
            Self::Null => Some(()),
            Self::String(s) => text.push(s),
            Self::ResolvedImage(image) => text.push(&image.name),
            Self::Formatted(label) => label.sections.iter().try_for_each(|section| text.push(&section.text)),
            Self::Number(n) => write_js_number(&mut text, *n).ok(),
            Self::Color(color) => text.push(&color.to_css_string()),
            Self::ProjectionDefinition(p) if p.from == p.to && p.transition == 1.0 => text.push(&p.from),
            Self::ProjectionDefinition(p) => {
                text.push("[")?;
                text.quoted(&p.from)?;
                text.push(",")?;
                text.quoted(&p.to)?;
                text.push(",")?;
                write_js_number(&mut text, p.transition).ok()?;
                text.push("]")
            }
            _ => text.payload(self),
        }
    }

    pub(crate) fn json_text(&self) -> String {
        let mut out = String::new();
        Text { out: &mut out, limit: usize::MAX }.nested(self).expect("unbounded JSON");
        out
    }
}

impl Text<'_> {
    fn push(&mut self, s: &str) -> Option<()> {
        if s.len() > self.limit.saturating_sub(self.out.len()) {
            return None;
        }
        self.out.push_str(s);
        Some(())
    }

    fn quoted(&mut self, s: &str) -> Option<()> {
        // The quotes alone add two bytes. Escaping can only increase the size.
        if s.len().saturating_add(2) > self.limit.saturating_sub(self.out.len()) {
            return None;
        }
        #[cfg(feature = "std")]
        return serde_json::to_writer(self, s).ok();
        #[cfg(not(feature = "std"))]
        {
            use core::fmt::Write;
            self.push("\"")?;
            let mut start = 0;
            for (i, byte) in s.bytes().enumerate() {
                if byte >= 32 && !matches!(byte, b'"' | b'\\') {
                    continue;
                }
                self.push(&s[start..i])?;
                match byte {
                    b'"' => self.push("\\\"")?,
                    b'\\' => self.push("\\\\")?,
                    8 => self.push("\\b")?,
                    12 => self.push("\\f")?,
                    b'\n' => self.push("\\n")?,
                    b'\r' => self.push("\\r")?,
                    b'\t' => self.push("\\t")?,
                    _ => write!(self, "\\u{byte:04x}").ok()?,
                }
                start = i + 1;
            }
            self.push(&s[start..])?;
            self.push("\"")
        }
    }

    fn number(&mut self, n: f64) -> Option<()> {
        if n.is_finite() { write_js_number(self, n).ok() } else { self.push("null") }
    }

    fn array<T>(&mut self, items: &[T], mut write: impl FnMut(&mut Self, &T) -> Option<()>) -> Option<()> {
        self.push("[")?;
        for (index, item) in items.iter().enumerate() {
            if index != 0 {
                self.push(",")?;
            }
            write(self, item)?;
        }
        self.push("]")
    }

    fn nested(&mut self, value: &Value) -> Option<()> {
        if value.has_values_wrapper() {
            self.push("{\"values\":")?;
            self.payload(value)?;
            self.push("}")
        } else {
            self.payload(value)
        }
    }

    fn payload(&mut self, value: &Value) -> Option<()> {
        match value {
            Value::Null => self.push("null"),
            Value::Bool(b) => self.push(if *b { "true" } else { "false" }),
            Value::String(s) => self.quoted(s),
            Value::Number(n) => self.number(*n),
            Value::Array(items) | Value::VariableAnchorOffsetCollection(items) => self.array(items, Self::nested),
            Value::Padding(items) => self.array(items.as_slice(), |w, n| w.number(*n)),
            Value::NumberArray(items) => self.array(items, |w, n| w.number(*n)),
            Value::ColorArray(colors) => self.array(colors, Self::color),
            Value::Object(entries) => {
                self.push("{")?;
                for (index, (key, item)) in entries.iter().enumerate() {
                    if index != 0 {
                        self.push(",")?;
                    }
                    self.quoted(key)?;
                    self.push(":")?;
                    self.nested(item)?;
                }
                self.push("}")
            }
            Value::Color(color) => self.color(color),
            Value::ResolvedImage(image) => self.image(image),
            Value::Formatted(label) => {
                self.push("{\"sections\":")?;
                self.array(&label.sections, Self::section)?;
                self.push("}")
            }
            Value::Collator(c) => {
                self.push("{\"locale\":")?;
                self.optional_string(c.locale.as_deref())?;
                self.push(",\"sensitivity\":")?;
                self.quoted(c.sensitivity())?;
                self.push(",\"collator\":{}}")
            }
            Value::ProjectionDefinition(p) => {
                self.push("{\"from\":")?;
                self.quoted(&p.from)?;
                self.push(",\"to\":")?;
                self.quoted(&p.to)?;
                self.push(",\"transition\":")?;
                self.number(p.transition)?;
                self.push("}")
            }
        }
    }

    fn optional_string(&mut self, value: Option<&str>) -> Option<()> {
        match value {
            Some(s) => self.quoted(s),
            None => self.push("null"),
        }
    }

    fn color(&mut self, color: &Color) -> Option<()> {
        self.push("{\"r\":")?;
        let [r, g, b, a] = color.premultiplied_rgba();
        self.number(r)?;
        self.push(",\"g\":")?;
        self.number(g)?;
        self.push(",\"b\":")?;
        self.number(b)?;
        self.push(",\"a\":")?;
        self.number(a)?;
        self.push("}")
    }

    fn image(&mut self, image: &ResolvedImage) -> Option<()> {
        self.push("{\"name\":")?;
        self.quoted(&image.name)?;
        self.push(if image.available { ",\"available\":true}" } else { ",\"available\":false}" })
    }

    fn section(&mut self, section: &FormattedSection) -> Option<()> {
        self.push("{\"text\":")?;
        self.quoted(&section.text)?;
        self.push(",\"image\":")?;
        match &section.image {
            Some(image) => self.image(image)?,
            None => self.push("null")?,
        }
        self.push(",\"scale\":")?;
        match section.scale {
            Some(scale) => self.number(scale)?,
            None => self.push("null")?,
        }
        self.push(",\"fontStack\":")?;
        self.optional_string(section.font_stack.as_deref())?;
        self.push(",\"textColor\":")?;
        match &section.text_color {
            Some(color) => self.color(color)?,
            None => self.push("null")?,
        }
        self.push(",\"verticalAlign\":")?;
        self.optional_string(section.vertical_align.as_deref())?;
        self.push("}")
    }
}

impl core::fmt::Write for Text<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.push(s).ok_or(core::fmt::Error)
    }
}

// serde_json emits whole UTF-8 fragments and ASCII escape sequences.
#[cfg(feature = "std")]
impl io::Write for Text<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let s = core::str::from_utf8(bytes).map_err(|_| io::ErrorKind::InvalidData)?;
        self.push(s).ok_or(io::ErrorKind::WriteZero)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intl::Collator;
    use crate::value::{Formatted, ProjectionDefinition, js_stringify};
    use alloc::sync::Arc;

    #[test]
    fn bounded_escaping_matches_json_for_control_characters_and_utf8() {
        let input = format!("駅{}\\\"🌍", (0u8..=31).map(char::from).collect::<String>());
        let expected = serde_json::to_string(&input).unwrap();
        let mut out = String::new();
        assert!(Text { out: &mut out, limit: expected.len() }.quoted(&input).is_some());
        assert_eq!(out, expected);
        out.clear();
        assert!(Text { out: &mut out, limit: expected.len() - 1 }.quoted(&input).is_none());
        assert!(out.len() < expected.len());
    }

    #[test]
    fn nested_text_matches_the_public_json_view() {
        let image = Arc::new(ResolvedImage { name: "a\"b".into(), available: true });
        let label = Formatted {
            sections: vec![
                FormattedSection {
                    text: "駅\n".into(),
                    image: Some(image.clone()),
                    scale: Some(1e-8),
                    font_stack: Some("日本語".into()),
                    text_color: Some(Color::BLACK),
                    vertical_align: Some("top".into()),
                },
                FormattedSection::default(),
            ],
        };
        let values = Value::Array(Arc::from(vec![
            Value::Formatted(Arc::new(label)),
            Value::ResolvedImage(image),
            Value::ProjectionDefinition(Arc::new(ProjectionDefinition {
                from: "A".into(),
                to: "B".into(),
                transition: 0.25,
            })),
            Value::Collator(Arc::new(Collator {
                locale: Some("sv".into()),
                case_sensitive: true,
                diacritic_sensitive: false,
            })),
            Value::color(Color::TRANSPARENT),
            Value::padding([0., -0., f64::NAN, f64::INFINITY]),
            Value::NumberArray(Arc::from(vec![1e-9, 1e21])),
        ]));
        assert_eq!(values.to_js_string(), js_stringify(&values.to_json()));
    }
}
