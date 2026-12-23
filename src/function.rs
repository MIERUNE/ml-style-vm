//! Evaluate legacy functions directly. Expression conversion shares the input
//! parsing, but style functions have their own fallback and interpolation rules.

use crate::color::{Color, ColorSpace};
use crate::convert::{FunctionType, Stop, by_zoom, stops};
use crate::expr::{self, Interpolation};
use crate::hash::HashMap;
use crate::spec::EnumValues;
use crate::value::{Formatted, ResolvedImage, js_number_to_string};
use crate::{EvalContext, Spec, Value};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::string::ToString;
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::Value as J;

#[derive(Debug, Clone)]
pub(crate) struct LegacyFunction {
    domain: Domain,
    property: Option<String>,
    kind: FunctionType,
    base: f64,
    fallback: Value,
    output_type: String,
    enum_values: EnumValues,
    space: ColorSpace,
}

#[derive(Debug, Clone)]
enum Domain {
    Camera(Table),
    Source(Table),
    Composite(Samples<Table>),
}

#[derive(Debug, Clone)]
struct Table {
    samples: Samples<Value>,
    // Indices keep only one copy of each output, also used by camera_outputs.
    categories: Option<Categories>,
}

#[derive(Debug, Clone)]
enum Categories {
    // Both signs of zero compare equal.
    Numbers(HashMap<u64, usize>),
    Text { key_type: &'static str, indices: HashMap<String, usize> },
}

#[derive(Debug, Clone)]
struct Samples<T> {
    rows: Vec<(f64, T)>,
    sorted: bool,
}

impl<T> Samples<T> {
    fn new(rows: Vec<(f64, T)>) -> Self {
        let sorted = rows.is_sorted_by(|a, b| a.0 <= b.0);
        Self { rows, sorted }
    }

    fn labels(&self) -> Vec<f64> {
        self.rows.iter().map(|(label, _)| *label).collect()
    }

    // Ordered stops are the common case. Retain the original order and last
    // matching stop for permissively accepted, out-of-order input.
    fn sample(&self, x: f64, base: Option<f64>, read: impl Fn(&T) -> Value, f: &LegacyFunction) -> Value {
        let Some((first, start)) = self.rows.first() else { return f.fallback.clone() };
        let (last, end) = self.rows.last().unwrap();
        if self.rows.len() == 1 || x <= *first {
            return read(start);
        }
        if x >= *last {
            return read(end);
        }
        let lower = if self.sorted {
            self.rows.partition_point(|(label, _)| *label <= x).saturating_sub(1)
        } else {
            self.rows.iter().rposition(|(label, _)| *label <= x).unwrap_or(0)
        };
        let (lo, a) = &self.rows[lower];
        let left = read(a);
        let Some(base) = base else { return left };
        let (hi, b) = &self.rows[lower + 1];
        let right = read(b);
        if left.is_null() || right.is_null() {
            return Value::Null;
        }
        let t = Interpolation::Exponential(base).factor(x, *lo, *hi);
        interpolate(&f.output_type, &left, &right, t, f.space)
    }
}

impl Categories {
    fn compile<'a>(rows: impl ExactSizeIterator<Item = Stop<'a>> + Clone) -> Self {
        let key_type = match rows.clone().next().map(|(input, _)| input) {
            Some(J::Number(_)) => "number",
            Some(J::Bool(_)) => "boolean",
            Some(J::String(_)) | None => "string",
            _ => "object",
        };

        // Mixed stops can share a text key (e.g. 2 and "2"). Keep the
        // permissive legacy lookup for those definitions.
        if key_type == "number" && rows.clone().all(|(input, _)| input.as_f64().is_some()) {
            let indices = rows.enumerate().map(|(i, (input, _))| (crate::hash::number_key(input.as_f64().unwrap()), i));
            return Self::Numbers(indices.collect());
        }

        let indices = rows
            .enumerate()
            .map(|(i, (input, _))| {
                let key = match input {
                    J::String(s) => s.clone(),
                    J::Number(n) => js_number_to_string(n.as_f64().unwrap_or(f64::NAN)),
                    J::Bool(b) => b.to_string(),
                    J::Null => "null".into(),
                    _ => String::new(),
                };
                (key, i)
            })
            .collect();
        Self::Text { key_type, indices }
    }

    fn index(&self, input: &Value) -> Option<usize> {
        match self {
            Self::Numbers(indices) => indices.get(&crate::hash::number_key(input.as_f64()?)).copied(),
            Self::Text { key_type, indices } if legacy_type_name(input) == *key_type => {
                let owned;
                let label = match input {
                    Value::String(s) => s.as_ref(),
                    Value::Bool(true) => "true",
                    Value::Bool(false) => "false",
                    other => {
                        owned = other.to_js_string();
                        &owned
                    }
                };
                indices.get(label).copied()
            }
            Self::Text { .. } => None,
        }
    }
}

impl Table {
    fn compile<'a>(rows: impl ExactSizeIterator<Item = Stop<'a>> + Clone, kind: FunctionType, spec: &Spec<'_>) -> Self {
        let categories = (kind == FunctionType::Categorical).then(|| Categories::compile(rows.clone()));
        let samples = rows
            .map(|(input, output)| {
                (input.as_f64().unwrap_or(f64::NAN), decode_function_output(output, spec).unwrap_or(Value::Null))
            })
            .collect();
        Self { samples: Samples::new(samples), categories }
    }

    fn evaluate(&self, input: &Value, base: f64, f: &LegacyFunction) -> Value {
        match f.kind {
            FunctionType::Identity => f.identity(input).unwrap_or_else(|| f.fallback.clone()),
            FunctionType::Categorical => match self.categories.as_ref().and_then(|map| map.index(input)) {
                Some(index) => self.samples.rows[index].1.clone(),
                None => f.fallback.clone(),
            },
            FunctionType::Interval | FunctionType::Exponential => {
                let Value::Number(x) = input else { return f.fallback.clone() };
                let base = (f.kind == FunctionType::Exponential).then_some(base);
                self.samples.sample(*x, base, Value::clone, f)
            }
        }
    }
}

fn legacy_type_name(value: &Value) -> &'static str {
    match value {
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Bool(_) => "boolean",
        Value::Array(_) => "array",
        Value::Null => "null",
        _ => "object",
    }
}

fn decode_function_output(json: &J, spec: &Spec<'_>) -> Option<Value> {
    crate::decode_property_value(json, spec.ty)
}

impl LegacyFunction {
    #[cfg(feature = "paint-columns")]
    pub(crate) fn output_type(&self) -> &str {
        &self.output_type
    }

    #[cfg(test)]
    pub(crate) fn new(params: &J, spec: &J) -> Option<Self> {
        Self::compile(params, &Spec::from_json(spec))
    }

    pub(crate) fn compile(params: &J, spec: &Spec<'_>) -> Option<Self> {
        let kind = FunctionType::parse(params, spec.interpolated)?;
        let space = match params["colorSpace"].as_str().unwrap_or("rgb") {
            "rgb" => ColorSpace::Rgb,
            "lab" => ColorSpace::Lab,
            "hcl" => ColorSpace::Hcl,
            "oklab" => ColorSpace::Oklab,
            "oklch" => ColorSpace::Oklch,
            _ => return None,
        };
        let typed = matches!(spec.ty, "color" | "padding" | "numberArray" | "colorArray");
        let fallback = params
            .get("default")
            .filter(|d| !typed || crate::value::json_truthy(d))
            .and_then(|d| decode_function_output(d, spec))
            .or_else(|| spec.default_json().and_then(|d| decode_function_output(d, spec)))
            .unwrap_or(Value::Null);
        let rows = params["stops"].as_array().map_or(&[][..], Vec::as_slice);
        if kind == FunctionType::Identity {
            params["property"].as_str()?;
        } else if rows.iter().any(|row| row.as_array().is_none_or(|pair| pair.len() != 2)) {
            return None;
        }
        let domain = if rows.first().is_some_and(|row| row[0].is_object()) {
            // A numeric zoom is a JS number. Group integer and float spellings
            // together, including the two signs of zero.
            let groups = by_zoom(rows, |label| crate::hash::number_key(label.as_f64().unwrap_or_default()));
            let tables = groups
                .into_iter()
                .map(|(zoom, group)| (f64::from_bits(zoom), Table::compile(group.into_iter(), kind, spec)))
                .collect();
            Domain::Composite(Samples::new(tables))
        } else {
            let table = Table::compile(stops(rows), kind, spec);
            if params.get("property").is_some() { Domain::Source(table) } else { Domain::Camera(table) }
        };
        Some(Self {
            domain,
            kind,
            fallback,
            space,
            property: params["property"].as_str().map(str::to_owned),
            base: params["base"].as_f64().unwrap_or(1.0),
            output_type: spec.ty.to_owned(),
            enum_values: if kind == FunctionType::Identity && spec.ty == "enum" {
                spec.enum_values()
            } else {
                EnumValues::Static(&[])
            },
        })
    }

    pub(crate) fn empty_camera_default(&self) -> Option<&Value> {
        matches!(&self.domain, Domain::Camera(table) if table.samples.rows.is_empty()).then_some(&self.fallback)
    }

    pub fn is_zoom_dependent(&self) -> bool {
        !matches!(self.domain, Domain::Source(_))
    }

    pub fn is_composite(&self) -> bool {
        matches!(self.domain, Domain::Composite(_))
    }

    pub(crate) fn property(&self) -> Option<&str> {
        self.property.as_deref()
    }

    pub(crate) fn camera_outputs(&self) -> impl Iterator<Item = &Value> {
        let Domain::Camera(table) = &self.domain else { unreachable!("only camera functions expand tokens") };
        table.samples.rows.iter().map(|(_, value)| value).chain(core::iter::once(&self.fallback))
    }

    /// Return GL JS zoom stops and interpolation metadata for rendering.
    /// Legacy composite functions report linear interpolation for symbol sizes,
    /// even when direct evaluation uses a non-unit exponential base.
    pub fn zoom_curve(&self) -> (Vec<f64>, Option<Interpolation>) {
        let interpolation = Some(Interpolation::Exponential(self.base));
        match &self.domain {
            Domain::Composite(tables) => (tables.labels(), Some(Interpolation::Linear)),
            Domain::Camera(table) => {
                (table.samples.labels(), interpolation.filter(|_| self.kind == FunctionType::Exponential))
            }
            Domain::Source(_) => (Vec::new(), None),
        }
    }

    pub fn evaluate(&self, ctx: &EvalContext) -> Value {
        let zoom = ctx.environment.globals.zoom;
        let input = || ctx.properties()?.get(self.property()?);
        match &self.domain {
            Domain::Camera(table) => table.evaluate(&Value::Number(zoom), self.base, self),
            Domain::Source(table) => {
                input().map_or_else(|| self.fallback.clone(), |v| table.evaluate(&v.to_value(), self.base, self))
            }
            Domain::Composite(tables) => {
                let value = input();
                tables.sample(
                    zoom,
                    Some(self.base),
                    |table| value.map_or_else(|| self.fallback.clone(), |v| table.evaluate(&v.to_value(), 1.0, self)),
                    self,
                )
            }
        }
    }

    fn identity(&self, value: &Value) -> Option<Value> {
        match self.output_type.as_str() {
            "color" => Color::parse(value.as_str()?).map(Value::color),
            "formatted" => Some(Value::Formatted(Formatted::plain(js_to_string(value)))),
            // `ResolvedImage.fromString` returns null for an empty name, and `coalesce` keeps
            // that null instead of the function default. A null input throws in GL JS, and
            // the specification default, which is absent, applies. Both mean no image.
            "resolvedImage" => {
                let name = js_to_string(value);
                Some(if name.is_empty() || value.is_null() {
                    Value::Null
                } else {
                    Value::ResolvedImage(Arc::new(ResolvedImage { name, available: false }))
                })
            }
            ty @ ("padding" | "numberArray" | "colorArray") => expr::convert_property_array(ty, value),
            "enum" => {
                let name = value.as_str()?;
                self.enum_values.contains(name).then(|| value.clone())
            }
            ty => (ty == legacy_type_name(value)).then(|| value.clone()),
        }
    }
}

/// JavaScript `String(value)` for feature property values, which GL JS applies to identity
/// inputs of formatted and image properties: arrays join their items with commas (null items
/// print as empty) and objects print as `[object Object]`, unlike the expression `to-string`.
fn js_to_string(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let mut out = String::new();
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                if !item.is_null() {
                    out.push_str(&js_to_string(item));
                }
            }
            out
        }
        Value::Object(_) => "[object Object]".into(),
        _ => value.to_js_string(),
    }
}

/// Types without an interpolation rule retain the value of the lower stop.
fn interpolate(spec_type: &str, a: &Value, b: &Value, t: f64, space: ColorSpace) -> Value {
    let lerp = |x, y| expr::lerp_number(x, y, t);
    match (spec_type, a, b) {
        ("number", Value::Number(x), Value::Number(y)) => Value::Number(lerp(*x, *y)),
        ("color", Value::Color(x), Value::Color(y)) => Value::color(Color::interpolate(x, y, t, space)),
        ("padding", Value::Padding(x), Value::Padding(y)) => Value::padding(expr::lerp_padding(x, y, t)),
        ("numberArray", Value::NumberArray(x), Value::NumberArray(y)) if x.len() == y.len() => {
            Value::NumberArray(x.iter().zip(y.iter()).map(|(p, q)| lerp(*p, *q)).collect())
        }
        ("colorArray", Value::ColorArray(x), Value::ColorArray(y)) if x.len() == y.len() => {
            Value::ColorArray(x.iter().zip(y.iter()).map(|(p, q)| Color::interpolate(p, q, t, space)).collect())
        }
        // GL JS blends over the lower array, as `zip` does here when the upper one is at
        // least as long. Strings and a shorter upper array give unusable values in GL JS,
        // such as `["ANaN"]` or a trailing NaN. Keep the lower stop, as the converted `step`
        // expression does.
        ("array", Value::Array(x), Value::Array(y))
            if x.len() <= y.len()
                && x.iter().zip(y.iter()).all(|(p, q)| p.as_f64().is_some() && q.as_f64().is_some()) =>
        {
            Value::Array(
                x.iter()
                    .zip(y.iter())
                    .map(|(p, q)| Value::Number(lerp(p.as_f64().unwrap(), q.as_f64().unwrap())))
                    .collect(),
            )
        }
        _ => a.clone(),
    }
}

#[cfg(test)]
#[path = "function_tests.rs"]
mod tests;

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Reader, Result, Wire, Writer};
    record!(LegacyFunction { domain, property, kind, base, fallback, output_type, enum_values, space });

    variants!(Domain {
        0 => Camera(a),
        1 => Source(a),
        2 => Composite(a),
    });

    impl Wire for Table {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.samples)?;
            w.put(&self.categories)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            let table = Self { samples: r.get()?, categories: r.get()? };
            let invalid = |&i: &usize| i >= table.samples.rows.len();
            let bad = match &table.categories {
                Some(Categories::Numbers(map)) => map.values().any(invalid),
                Some(Categories::Text { indices, .. }) => indices.values().any(invalid),
                None => false,
            };
            if bad {
                return Err(crate::archive::Corrupt);
            }
            Ok(table)
        }
    }

    variants!(Categories {
        0 => Numbers(a),
        1 => Text{key_type, indices},
    });

    impl<T: Wire> Wire for Samples<T> {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.rows)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            Ok(Self::new(r.get()?))
        }
    }
}
