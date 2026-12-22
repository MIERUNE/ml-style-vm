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

    /// Use an owned or shared object of VM values directly as overrides.
    pub fn from_object(values: impl Into<Arc<Object>>) -> Self {
        Self(values.into())
    }

    /// Set one override, copying the map only if another snapshot shares it.
    /// [`Value::Null`] remains visible in [`Self::values`] but reads as the style default.
    #[must_use]
    pub fn with_value(mut self, key: &str, value: impl Into<Value>) -> Self {
        let value = value.into();
        if self.0.get(key).is_some_and(|old| old.cache_eq(&value)) {
            return self;
        }
        let values = Arc::make_mut(&mut self.0);
        if let Some(slot) = values.get_mut(key) {
            *slot = value;
        } else {
            values.insert(key.into(), value);
        }
        self
    }

    /// Remove one override, restoring the style default for that key.
    #[must_use]
    pub fn without_key(mut self, key: &str) -> Self {
        if self.0.contains_key(key) {
            Arc::make_mut(&mut self.0).remove(key);
        }
        self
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
        let mut comparison = crate::value::StructuralEq::default();
        self.overrides_eq(other, |a, b| comparison.values(a, b))
    }

    /// Compare overrides for reuse with the same defaults and other evaluation inputs.
    /// Like [Value::cache_eq], this preserves array and object identity across keys.
    /// Null overrides still behave like absent keys.
    pub fn cache_eq(&self, other: &Self) -> bool {
        self.overrides_eq(other, Value::cache_eq)
    }

    /// Keys whose effective override differs between two snapshots under [`Value::cache_eq`].
    ///
    /// Yields each changed key at most once. `None` is treated as an empty override snapshot and
    /// `Value::Null` entries behave like absent keys, matching [`Self::cache_eq`]. Returns an
    /// empty iterator immediately when both sides share the same snapshot (`Arc::ptr_eq`).
    pub fn changed_keys<'a>(previous: Option<&'a Self>, next: Option<&'a Self>) -> impl Iterator<Item = &'a str> {
        let same = matches!((previous, next), (Some(a), Some(b)) if Arc::ptr_eq(&a.0, &b.0));
        let prev = (!same).then_some(previous).flatten().map(|s| s.0.as_ref());
        let curr = (!same).then_some(next).flatten().map(|s| s.0.as_ref());
        let removed_or_changed = prev.into_iter().flat_map(move |p| {
            p.iter().filter_map(move |(k, va)| {
                if va.is_null() {
                    return None;
                }
                let unchanged = curr.and_then(|n| n.get(k)).is_some_and(|vb| !vb.is_null() && va.cache_eq(vb));
                (!unchanged).then_some(k.as_ref())
            })
        });
        let added = curr.into_iter().flat_map(move |n| {
            n.iter().filter_map(move |(k, vb)| {
                if vb.is_null() {
                    return None;
                }
                let existed = prev.and_then(|p| p.get(k)).is_some_and(|va| !va.is_null());
                (!existed).then_some(k.as_ref())
            })
        });
        removed_or_changed.chain(added)
    }

    fn overrides_eq<'a>(&'a self, other: &'a Self, mut equal: impl FnMut(&'a Value, &'a Value) -> bool) -> bool {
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
        Self::from_object(values)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::style::StyleCompiler;
    use serde_json::json;

    #[test]
    fn single_key_updates_preserve_other_values_and_shared_snapshots() {
        let object = Object::from_iter([("keep".into(), Value::from_json(&json!([1])))]);
        let before = GlobalState::from_object(object).with_value("width", 3.);
        let unchanged = before.clone().with_value("width", 3.).without_key("absent");
        assert!(Arc::ptr_eq(&before.0, &unchanged.0));

        let after = before.clone().with_value("width", 6.);
        assert_eq!(before.values()["width"].as_f64(), Some(3.));
        assert_eq!(after.values()["width"].as_f64(), Some(6.));
        assert!(GlobalState::changed_keys(Some(&before), Some(&after)).eq(["width"]));

        let cleared = after.clone().with_value("width", Value::Null);
        let removed = after.without_key("width");
        assert!(cleared.values()["width"].is_null());
        assert!(!removed.values().contains_key("width"));
        assert!(cleared.cache_eq(&removed));
        assert!(GlobalState::changed_keys(Some(&before), Some(&removed)).eq(["width"]));
    }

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
            let separate = shared.clone().with_value("y", Value::from_json(&input));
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
    fn changed_keys_matches_cache_eq_and_deduplicates() {
        fn collect<'a>(a: Option<&'a GlobalState>, b: Option<&'a GlobalState>) -> Vec<&'a str> {
            let mut keys: Vec<&'a str> = GlobalState::changed_keys(a, b).collect();
            let raw_len = keys.len();
            keys.sort_unstable();
            keys.dedup();
            assert_eq!(keys.len(), raw_len, "duplicate key yielded");
            keys
        }

        assert!(collect(None, None).is_empty());
        let a = GlobalState::from_values(&json!({"x": 0.0, "y": null, "keep": "a", "drop": 1})).unwrap();
        assert!(collect(Some(&a), Some(&a)).is_empty());
        assert!(collect(Some(&a), Some(&a.clone())).is_empty());
        assert_eq!(collect(None, Some(&a)), ["drop", "keep", "x"]);
        assert_eq!(collect(Some(&a), None), ["drop", "keep", "x"]);

        // Null and absent keys are equivalent in both directions.
        let same_eff = GlobalState::from_values(&json!({"x": 0.0, "keep": "a", "drop": 1, "z": null})).unwrap();
        assert!(collect(Some(&a), Some(&same_eff)).is_empty());
        assert!(a.cache_eq(&same_eff));

        // Signed zero, value changes, removals (including to null), and additions.
        let b = GlobalState::from_values(&json!({"x": -0.0, "y": 2, "keep": "a", "drop": null, "add": true})).unwrap();
        assert_eq!(collect(Some(&a), Some(&b)), ["add", "drop", "x", "y"]);
        assert_eq!(collect(Some(&b), Some(&a)), ["add", "drop", "x", "y"]);
        assert!(!a.cache_eq(&b));

        // Array and object reference identity follow Value::cache_eq.
        for input in [json!([1]), json!({"k": 1})] {
            let shared = Value::from_json(&input);
            let s1 = GlobalState::from(Arc::new(Object::from_iter([("a".into(), shared.clone())])));
            let s2 = GlobalState::from(Arc::new(Object::from_iter([("a".into(), shared)])));
            let s3 = GlobalState::from(Arc::new(Object::from_iter([("a".into(), Value::from_json(&input))])));
            assert!(collect(Some(&s1), Some(&s2)).is_empty());
            assert!(s1.cache_eq(&s2));
            assert_eq!(collect(Some(&s1), Some(&s3)), ["a"]);
            assert!(!s1.cache_eq(&s3));
        }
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
