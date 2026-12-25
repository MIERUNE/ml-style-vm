use super::{Diagnostic, DiagnosticCode, J, Severity};
use crate::Errors;
use alloc::string::String;

/// Optional inclusive limits for style JSON text. The default retains the
/// existing 127-container nesting check and adds no other restrictions.
///
/// Use [`super::Style::parse_str_with_limits`] for strict compilation or
/// [`Self::parse_json`] to apply the same policy before linting or editing.
/// These limits describe input size, not the cost of subsequent operations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct StyleLimits {
    /// UTF-8 bytes, including whitespace. Checked before scanning the text.
    pub max_bytes: Option<usize>,
    /// JSON values, including the root, containers and inline source data.
    /// Object keys do not count separately. Duplicate members count each time.
    pub max_values: Option<usize>,
    /// Entries in the root `layers` array, checked after deserialization.
    pub max_layers: Option<usize>,
}

impl StyleLimits {
    /// Set the inclusive limit on UTF-8 bytes, including whitespace.
    #[must_use]
    pub fn with_max_bytes(mut self, limit: usize) -> Self {
        self.max_bytes = Some(limit);
        self
    }

    /// Set the inclusive limit on JSON values, including the root and containers.
    #[must_use]
    pub fn with_max_values(mut self, limit: usize) -> Self {
        self.max_values = Some(limit);
        self
    }

    /// Set the inclusive limit on entries in the root `layers` array.
    #[must_use]
    pub fn with_max_layers(mut self, limit: usize) -> Self {
        self.max_layers = Some(limit);
        self
    }

    /// Decode JSON and check the input limits without compiling or validating
    /// the style. The value count is checked before building the JSON tree.
    pub fn parse_json(self, text: &str) -> Result<J, Errors<Diagnostic>> {
        let error = |path: &str, message: String| {
            Errors::from(vec![Diagnostic {
                severity: Severity::Error,
                code: DiagnosticCode::Structure,
                path: path.into(),
                message,
            }])
        };
        if let Some(limit) = self.max_bytes
            && text.len() > limit
        {
            return Err(error("", format!("Style JSON exceeds the limit of {limit} bytes.")));
        }
        let value = crate::compile::parse_json_str(text, self.max_values).map_err(|message| error("", message))?;
        if let Some(limit) = self.max_layers
            && value.get("layers").and_then(J::as_array).is_some_and(|layers| layers.len() > limit)
        {
            return Err(error("layers", format!("Style exceeds the limit of {limit} layers.")));
        }
        Ok(value)
    }
}
