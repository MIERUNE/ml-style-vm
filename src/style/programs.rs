use super::{Builtin, Declared, LayerType, PropertyMap};
use crate::{Expression, Object, ParseError, PropertyValue, Spec, Value, hash::HashMap};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::hash::{BuildHasher, Hash, Hasher};
use serde_json::Value as J;

// Growing a compilation table should not walk every stored JSON tree again.
// Keep the original key for equality, including when two syntax trees hash alike.
#[derive(PartialEq, Eq)]
pub(super) struct Prehashed<K> {
    hash: u64,
    key: K,
}

impl<K: Hash> Prehashed<K> {
    pub(super) fn new(key: K) -> Self {
        Self { hash: crate::hash::KeyState::default().hash_one(&key), key }
    }
}

impl<K> Hash for Prehashed<K> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        state.write_u64(self.hash);
    }
}

// JSON equality ignores object order and the sign of zero. Both can be observed
// in literal values, so sharing a compiled program needs a stricter check.
#[derive(Clone, Copy)]
pub(crate) struct Syntax<'a>(pub(crate) &'a J);

impl PartialEq for Syntax<'_> {
    fn eq(&self, other: &Self) -> bool {
        match (self.0, other.0) {
            (J::Number(a), J::Number(b)) if a.is_f64() && b.is_f64() => {
                a.as_f64().unwrap().to_bits() == b.as_f64().unwrap().to_bits()
            }
            (J::Array(a), J::Array(b)) => a.iter().map(Syntax).eq(b.iter().map(Syntax)),
            (J::Object(a), J::Object(b)) => {
                a.iter().map(|(k, v)| (k, Syntax(v))).eq(b.iter().map(|(k, v)| (k, Syntax(v))))
            }
            (a, b) => a == b,
        }
    }
}
impl Eq for Syntax<'_> {}
impl core::hash::Hash for Syntax<'_> {
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        crate::hash::hash_json(self.0, state);
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Declaration<'a> {
    Filter,
    Builtin(u8),
    Custom(Syntax<'a>),
}

pub(super) type SharedDefaults = Arc<[Option<PropertyValue>]>;

// The optional revision key lets an unchanged layer carry its expressions
// into the next cache without serializing them again.
pub(super) type ProgramEntry = (Arc<Expression>, Option<Arc<[u8]>>);

// Local to one compilation, so state defaults are fixed. The keys borrow the
// input. The expressions and default values can outlive the lookup tables.
pub(super) struct Programs<'a> {
    pub(super) reuse: Option<super::incremental::Reuse<'a>>,
    /// The caller checked the depth of every declaration, as `LayerCompiler::bounded`.
    pub(super) bounded: bool,
    expressions: HashMap<Prehashed<(Declaration<'a>, Syntax<'a>)>, ProgramEntry>,
    defaults: [Option<PropertyValue>; crate::keys::SPECS.len()],
    // The defaults of each layer type by slot, keyed by kind (layout or paint) and type.
    // The property maps of the layers share them.
    tables: Vec<((&'static str, usize), SharedDefaults)>,
}

impl Default for Programs<'_> {
    fn default() -> Self {
        Self {
            reuse: None,
            bounded: false,
            expressions: HashMap::default(),
            defaults: [const { None }; crate::keys::SPECS.len()],
            tables: Vec::new(),
        }
    }
}

impl<'a> Programs<'a> {
    /// `build` runs on an input whose depth has been checked.
    pub(super) fn get(
        &mut self,
        declaration: Declaration<'a>,
        input: &'a J,
        build: impl FnOnce() -> Result<Expression, Vec<ParseError>>,
    ) -> Result<Arc<Expression>, Vec<ParseError>> {
        use crate::hash::Entry;
        // Hashing, equality and incremental serialization all walk the input.
        if !self.bounded {
            crate::check_expression_depth(input)?;
        }
        let key = Prehashed::new((declaration, Syntax(input)));
        let (expr, key) = match self.expressions.entry(key) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                let program = match &mut self.reuse {
                    Some(cache) => cache.resolve(declaration, input, build)?,
                    None => (Arc::new(build()?), None),
                };
                e.insert(program)
            }
        };
        if let (Some(cache), Some(key)) = (&mut self.reuse, key) {
            cache.keys.push(key.clone());
        }
        Ok(expr.clone())
    }

    fn property_expression(
        &mut self,
        declaration: Declaration<'a>,
        input: &'a J,
        spec: &Spec<'a>,
        state: ExpressionState<'_>,
    ) -> Result<PropertyValue, Vec<ParseError>> {
        self.get(declaration, input, || crate::compile_bounded(input, spec, None, true).map(|e| state.apply(e)))
            .map(PropertyValue::from)
    }

    fn property_default(
        &mut self,
        declaration: Declaration<'a>,
        spec: &Spec<'a>,
        state: ExpressionState<'_>,
    ) -> PropertyValue {
        if let Declaration::Builtin(id) = declaration
            && let Some(value) = &self.defaults[id as usize]
        {
            return value.clone();
        }
        // Some defaults (such as heatmap-color) are expressions and share their program with
        // a layer that supplies the same expression explicitly.
        let value = spec
            .default_json()
            // The specification is not part of the checked declarations.
            .filter(|v| crate::is_expression(v) && crate::fits_depth(v, 0))
            .and_then(|v| self.property_expression(declaration, v, spec, state).ok())
            .unwrap_or_else(|| PropertyValue::from(crate::spec_default(spec)));
        // Array and object values compare by identity. Keep a fresh value for each layer.
        if let Declaration::Builtin(id) = declaration
            && !matches!(value.as_literal(), Some(Value::Array(_) | Value::Object(_)))
        {
            self.defaults[id as usize] = Some(value.clone());
        }
        value
    }
}

/// Convert literal property values to the runtime type required by their declaration.
pub(super) fn compile_non_expression(value: &J, spec: &Spec<'_>) -> Option<PropertyValue> {
    if crate::convert::is_function(value) {
        return crate::function::LegacyFunction::compile(value, spec).map(|f| PropertyValue::from_legacy(f.into()));
    }
    let v = match (spec.ty, value) {
        ("color", J::String(s)) => Value::color(crate::color::Color::parse(s)?),
        ("padding" | "numberArray" | "colorArray" | "variableAnchorOffsetCollection", _) => {
            // Count the implicit literal wrapper without building a temporary expression.
            crate::check_depth(value, 1).ok()?;
            crate::expr::convert_property_array(spec.ty, &Value::from_json(value))?
        }
        // Plain text-field values stay strings, like defaults and legacy stops.
        // The format expression constructs structured sections.
        _ => Value::from_json(value),
    };
    Some(PropertyValue::from(v))
}

#[derive(Clone, Copy)]
pub(super) enum ExpressionState<'a> {
    Shared(&'a Arc<Object>),
    Separate(&'a J),
}

impl ExpressionState<'_> {
    pub(super) fn apply(self, mut expression: Expression) -> Expression {
        if expression.dependencies().contains(crate::Dependencies::GLOBAL_STATE) {
            expression.dynamic_defaults = match self {
                Self::Shared(state) => Some(state.clone()),
                Self::Separate(state) => crate::state_from_json(Some(state)),
            };
        }
        expression
    }
}

pub(super) fn builtin_spec<K: Builtin>(index: usize, name: &str) -> Option<&'static Spec<'static>> {
    let key = K::from_name(name)?;
    (key.types() >> index & 1 != 0).then(|| &crate::keys::SPECS[K::IDS[index][key.slot()] as usize])
}

type PropertyReport<'r> = &'r mut dyn FnMut(&str, ParseError);

pub(super) fn compile_properties<'a, 'old, K: Builtin>(
    spec: Option<&'a J>,
    state: ExpressionState<'_>,
    given: &'a J,
    ty: &LayerType,
    programs: &mut Programs<'a>,
    reuse: impl Fn(usize, &str) -> Option<(&'old PropertyValue, Option<Declared>)>,
    report: PropertyReport<'_>,
) -> PropertyMap<K> {
    let kind = K::KIND;
    let written = given.as_object().into_iter().flatten();
    let unknown = |report: PropertyReport<'_>, name: &str| {
        report(
            name,
            ParseError {
                path: String::new(),
                message: format!("Unknown {kind} property {name:?} for {:?}.", ty.name()),
            },
        );
    };
    if let Some(spec) = spec {
        let mut map = PropertyMap::new(ty.index(), Arc::new([]));
        let Some(props) = spec.get(format!("{kind}_{}", ty.name())).and_then(J::as_object) else { return map };
        for (name, value) in written {
            if kind == "paint"
                && name
                    .strip_suffix("-transition")
                    .is_some_and(|base| props.get(base).is_some_and(|p| p["transition"] == true))
            {
                continue;
            }
            let Some(pspec) = props.get(name) else {
                unknown(report, name);
                continue;
            };
            let declaration = Declaration::Custom(Syntax(pspec));
            let (value, how, fallback) =
                compile_entry(Some(value), &Spec::from_json(pspec), state, programs, declaration);
            report_fallback(report, kind, name, fallback);
            map.insert(name, value, how);
        }
        for (name, pspec) in props.iter().filter(|(name, _)| given.get(name).is_none()) {
            let declaration = Declaration::Custom(Syntax(pspec));
            let (value, how, _) = compile_entry(None, &Spec::from_json(pspec), state, programs, declaration);
            map.insert(name, value, how);
        }
        return map;
    }
    let Some(index) = ty.index() else { return PropertyMap::new(None, Arc::new([])) };
    let defaults = match programs.tables.iter().find(|e| e.0 == (kind, index)) {
        Some(e) => e.1.clone(),
        None => {
            let defaults: Arc<[_]> = (0..K::slots(index).len())
                .map(|slot| builtin_entry::<K>(index, slot, None, state, programs).map(|e| e.0))
                .collect();
            programs.tables.push(((kind, index), defaults.clone()));
            defaults
        }
    };
    let mut map = PropertyMap::new(Some(index), defaults.clone());
    if let Some(props) = given.as_object() {
        map.reserve(props.len());
    }
    for (name, value) in written {
        if kind == "paint" && super::validation::paint_transition(ty.name(), name) {
            continue;
        }
        let Some(key) = K::from_name(name).filter(|k| map.has_slot(*k)) else {
            unknown(report, name);
            continue;
        };
        if let Some((old, how)) = reuse(key.slot(), name) {
            map.write(key.slot(), old.clone(), how);
            continue;
        }
        let (value, how, fallback) = builtin_entry::<K>(index, key.slot(), Some(value), state, programs).unwrap();
        report_fallback(report, kind, name, fallback);
        map.write(key.slot(), value, how);
    }
    // Array and object values compare by identity, so each layer has its own defaults of
    // these types.
    for (slot, default) in defaults.iter().enumerate() {
        if map.uses_shared_default(slot)
            && matches!(default.as_ref().and_then(PropertyValue::as_literal), Some(Value::Array(_) | Value::Object(_)))
        {
            let (value, how, _) = builtin_entry::<K>(index, slot, None, state, programs).unwrap();
            map.write(slot, value, how);
        }
    }
    map
}

fn report_fallback(report: PropertyReport<'_>, kind: &str, name: &str, fallback: Option<Fallback>) {
    match fallback {
        Some(Fallback::Invalid(errors)) => {
            for error in errors {
                report(name, error);
            }
        }
        Some(Fallback::Value) => report(
            name,
            ParseError { path: String::new(), message: format!("Could not compile {kind} property {name:?}.") },
        ),
        None => {}
    }
}

fn builtin_entry<'a, K: Builtin>(
    index: usize,
    slot: usize,
    given: Option<&'a J>,
    state: ExpressionState<'_>,
    programs: &mut Programs<'a>,
) -> Option<(PropertyValue, Option<Declared>, Option<Fallback>)> {
    K::slots(index)[slot]?;
    let id = K::IDS[index][slot];
    let pspec = &crate::keys::SPECS[id as usize];
    Some(compile_entry(given, pspec, state, programs, Declaration::Builtin(id)))
}

/// Why a property the layer writes compiles to its default.
enum Fallback {
    /// Errors with locations relative to the declaration.
    Invalid(Vec<ParseError>),
    /// The value does not convert to the property type.
    Value,
}

fn compile_entry<'a>(
    given: Option<&'a J>,
    pspec: &Spec<'a>,
    state: ExpressionState<'_>,
    programs: &mut Programs<'a>,
    declaration: Declaration<'a>,
) -> (PropertyValue, Option<Declared>, Option<Fallback>) {
    // Omission and null use the same default but remain distinguishable to callers.
    let (how, fallback) = match given {
        None => (None, None),
        Some(J::Null) => (Some(Declared::Null), None),
        Some(v) if crate::is_expression(v) => match programs.property_expression(declaration, v, pspec, state) {
            Ok(value) => return (value, Some(Declared::Expression), None),
            Err(errors) => (Some(Declared::Expression), Some(Fallback::Invalid(errors))),
        },
        Some(v) => match crate::parse::check_literal(v) {
            Err(error) => (Some(Declared::Value), Some(Fallback::Invalid(vec![error]))),
            Ok(()) => match compile_non_expression(v, pspec) {
                Some(value) => return (value, Some(Declared::Value), None),
                None => (Some(Declared::Value), Some(Fallback::Value)),
            },
        },
    };
    (programs.property_default(declaration, pspec, state), how, fallback)
}
