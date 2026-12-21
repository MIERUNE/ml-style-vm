use crate::{Object, ParseError, ParseErrors, Value};
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::Value as Json;

/// A shared snapshot of global state. Pass it to [`crate::EvalContext::with_global_state`].
/// As an override, a key set to null reads the same as a missing key.
#[derive(Debug, Clone, Default)]
pub struct GlobalState(pub(crate) Arc<Object>);

impl GlobalState {
    /// Read the style's `state` object, taking the `default` from each declaration.
    /// A declaration without a default contributes null.
    pub fn from_declarations(input: &Json) -> Result<Self, ParseErrors> {
        Self::check_declarations(input, true)?;
        Ok(Self(Arc::new(Self::defaults(input))))
    }

    pub(crate) fn check_declarations(input: &Json, require_objects: bool) -> Result<(), ParseErrors> {
        let mut errors = Vec::new();
        for (name, declaration) in Self::object(input)? {
            if require_objects && !declaration.is_object() {
                errors.push(ParseError {
                    path: format!("[{}]", Json::String(name.clone())),
                    message: "Expected a state declaration object.".into(),
                });
            } else if let Err(mut error) = crate::parse::check_literal(&declaration["default"]) {
                error.path.insert_str(0, &format!("[{}].default", Json::String(name.clone())));
                errors.push(error);
            }
        }
        if errors.is_empty() { Ok(()) } else { Err(errors.into()) }
    }

    /// Read a flat map of overrides. Object values are used as supplied.
    pub fn from_values(input: &Json) -> Result<Self, ParseErrors> {
        Self::object(input)?;
        crate::parse::check_literal(input).map_err(|error| vec![error])?;
        let Value::Object(values) = Value::from_json(input) else { unreachable!() };
        Ok(Self(values))
    }

    fn object(input: &Json) -> Result<&serde_json::Map<String, Json>, ParseErrors> {
        crate::check_depth(input, 0)?;
        input.as_object().ok_or_else(|| {
            vec![ParseError { path: String::new(), message: "Expected a global state object.".into() }].into()
        })
    }

    pub(crate) fn defaults(input: &Json) -> Object {
        let mut values = Object::new();
        for (name, declaration) in input.as_object().into_iter().flatten() {
            let default = &declaration["default"];
            let value =
                if crate::parse::check_literal(default).is_ok() { Value::from_json(default) } else { Value::Null };
            values.insert(name.as_str().into(), value);
        }
        values
    }

    /// Inspect the snapshot without copying it.
    pub fn values(&self) -> &Object {
        &self.0
    }

    /// Compare two global-state snapshots structurally by effective override values.
    ///
    /// Keys mapped to `Value::Null` behave identically to absent keys when overriding
    /// style defaults, so they are ignored during comparison.
    /// Use [cache_eq](Self::cache_eq) for expression cache invalidation.
    pub fn structural_eq(&self, other: &Self) -> bool {
        self.overrides_eq(other, Value::structural_eq)
    }

    /// Compare overrides for reuse with the same defaults and other evaluation inputs.
    /// Like [Value::cache_eq], this preserves array and object identity across keys.
    /// Null overrides still behave like absent keys.
    pub fn cache_eq(&self, other: &Self) -> bool {
        self.overrides_eq(other, Value::cache_eq)
    }

    fn overrides_eq(&self, other: &Self, equal: impl Fn(&Value, &Value) -> bool) -> bool {
        if Arc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        let count_a = self.0.iter().filter(|(_, v)| !v.is_null()).count();
        let count_b = other.0.iter().filter(|(_, v)| !v.is_null()).count();
        count_a == count_b
            && self.0.iter().filter(|(_, v)| !v.is_null()).all(|(k, va)| other.0.get(k).is_some_and(|vb| equal(va, vb)))
    }
}

impl From<Arc<Object>> for GlobalState {
    fn from(values: Arc<Object>) -> Self {
        Self(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::StyleCompiler;
    use serde_json::json;

    #[test]
    fn cache_comparison_preserves_identity_observed_by_expressions() {
        let expr = crate::compile_expression(
            &json!(["==", ["global-state", "x"], ["global-state", "y"]]),
            &json!({"type":"boolean"}),
            None,
        )
        .unwrap();
        let eval =
            |state| expr.try_evaluate(&crate::EvalContext::at_zoom(0.).with_global_state(state)).unwrap().as_bool();
        for input in [json!([1]), json!({"a":1})] {
            let x = Value::from_json(&input);
            let state = |y| GlobalState::from(Arc::new(Object::from_iter([("x".into(), x.clone()), ("y".into(), y)])));
            let shared = state(x.clone());
            let separate = state(Value::from_json(&input));
            assert!(shared.structural_eq(&separate));
            assert!(shared.cache_eq(&state(x.clone())));
            assert!(!shared.cache_eq(&separate));
            assert_eq!(eval(shared), Some(true));
            assert_eq!(eval(separate), Some(false));
        }
        let a = GlobalState::from_values(&json!({"x":0.0,"y":null})).unwrap();
        assert!(a.cache_eq(&a.clone()));
        assert!(a.cache_eq(&GlobalState::from_values(&json!({"x":0.0})).unwrap()));
        assert!(!a.cache_eq(&GlobalState::from_values(&json!({"x":-0.0})).unwrap()));
    }

    #[test]
    fn reusing_a_filter_without_state_releases_the_old_snapshot() {
        let mut compiler = StyleCompiler::default();
        let mut style = json!({"version":8,"state":{"unused":{"default":"old"}},
            "sources":{"s":{"type":"geojson","data":"points.json"}},
            "layers":[{"type":"line","id":"a","source":"s","filter":["==",["get","x"],1]}]});
        let (first, _) = compiler.compile(&style).into_parts();
        let old = Arc::downgrade(&first.global_state().0);
        style["state"]["unused"]["default"] = json!("new");
        let (second, _) = compiler.compile(&style).into_parts();
        assert!(Arc::ptr_eq(first.layers()[0].filter().unwrap(), second.layers()[0].filter().unwrap()));
        drop(first);
        assert!(old.upgrade().is_none());
    }
}

#[cfg(feature = "archive")]
wrapper!(GlobalState);
