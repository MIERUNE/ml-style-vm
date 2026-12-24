//! Property-based non-interference tests for `Dependencies`, `PropertyKeys`,
//! `LayerGlobalStateKeys`, `feature_state_keys`, and `style::optimize` monotonicity.
//!
//! Downstream renderers rely directly on static dependency and key sets to skip
//! bucket rebuilds and layer re-evaluation. A single under-reported bit or key
//! silently corrupts cached renders. These tests perturb every input dimension
//! and every key *not* reported by the static analysis and assert bit-exact
//! evaluation invariance.

use ml_style_vm::{
    CanonicalTileId, Environment, EvalContext, Feature, GeometryType, GlobalState, Globals, Object, Properties,
    PropertyValue, Value,
    analysis::{Dependencies as D, PropertyKeys, Scope},
    compile_expression, compile_filter,
    style::{Layout, Style, optimize, resolve_tokens},
};
use proptest::prelude::*;
use serde_json::{Value as J, json};
use std::collections::BTreeSet;
use std::sync::Arc;

// ---------------------------------------------------------------------------
// Bit-exact value & result comparison
// ---------------------------------------------------------------------------

fn color_bit_eq(x: &ml_style_vm::color::Color, y: &ml_style_vm::color::Color) -> bool {
    x.rgba().map(f64::to_bits) == y.rgba().map(f64::to_bits)
        && x.premultiplied_rgba().map(f64::to_bits) == y.premultiplied_rgba().map(f64::to_bits)
}

fn value_bit_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x.to_bits() == y.to_bits(),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Color(x), Value::Color(y)) => color_bit_eq(x, y),
        (Value::Padding(x), Value::Padding(y)) => x.map(f64::to_bits) == y.map(f64::to_bits),
        (Value::NumberArray(x), Value::NumberArray(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(u, v)| u.to_bits() == v.to_bits())
        }
        (Value::ColorArray(x), Value::ColorArray(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(u, v)| color_bit_eq(u, v))
        }
        (Value::Array(x), Value::Array(y))
        | (Value::VariableAnchorOffsetCollection(x), Value::VariableAnchorOffsetCollection(y)) => {
            x.len() == y.len() && x.iter().zip(y.iter()).all(|(u, v)| value_bit_eq(u, v))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| value_bit_eq(v, w)))
        }
        (Value::Formatted(x), Value::Formatted(y)) => {
            x.sections.len() == y.sections.len()
                && x.sections.iter().zip(y.sections.iter()).all(|(s1, s2)| {
                    s1.text == s2.text
                        && s1.image == s2.image
                        && s1.scale.map(f64::to_bits) == s2.scale.map(f64::to_bits)
                        && s1.font_stack == s2.font_stack
                        && s1.vertical_align == s2.vertical_align
                        && match (&s1.text_color, &s2.text_color) {
                            (Some(c1), Some(c2)) => color_bit_eq(c1, c2),
                            (None, None) => true,
                            _ => false,
                        }
                })
        }
        (Value::ResolvedImage(x), Value::ResolvedImage(y)) => x == y,
        (Value::ProjectionDefinition(x), Value::ProjectionDefinition(y)) => {
            x.from == y.from && x.to == y.to && x.transition.to_bits() == y.transition.to_bits()
        }
        _ => false,
    }
}

fn eval_result_bit_eq(
    a: &Result<Value, ml_style_vm::RuntimeError>,
    b: &Result<Value, ml_style_vm::RuntimeError>,
) -> bool {
    match (a, b) {
        (Ok(va), Ok(vb)) => value_bit_eq(va, vb),
        (Err(ea), Err(eb)) => ea.message == eb.message,
        _ => false,
    }
}

fn key_set_subset(after: &PropertyKeys, before: &PropertyKeys) -> bool {
    match (after, before) {
        (_, PropertyKeys::All) => true,
        (PropertyKeys::All, PropertyKeys::Known(_)) => false,
        (PropertyKeys::Known(a), PropertyKeys::Known(b)) => a.is_subset(b),
    }
}

// ---------------------------------------------------------------------------
// Input pools & perturbation helpers
// ---------------------------------------------------------------------------

const PROP_KEYS: [&str; 5] = ["p0", "p1", "p2", "p3", "dyn_key"];
const GS_KEYS: [&str; 4] = ["g0", "g1", "g2", "g3"];
const FS_KEYS: [&str; 4] = ["f0", "f1", "f2", "f3"];

fn make_object(entries: &[(&str, J)]) -> Object {
    let mut obj = Object::default();
    for (k, v) in entries {
        obj.insert(Arc::from(*k), Value::from_json(v));
    }
    obj
}

fn baseline_props() -> [(&'static str, J); 5] {
    [
        ("p0", json!(3.5)),
        ("p1", json!("road")),
        ("p2", json!(true)),
        ("p3", json!({"nested": 1})),
        ("dyn_key", json!("p0")),
    ]
}

fn alt_props() -> [(&'static str, J); 6] {
    [
        ("p0", json!(-99.25)),
        ("p1", json!("water")),
        ("p2", json!(false)),
        ("p3", json!({"nested": 42})),
        ("dyn_key", json!("p1")),
        ("extra_prop", json!("injected")),
    ]
}

fn baseline_gs() -> [(&'static str, J); 4] {
    [("g0", json!(2.0)), ("g1", json!("day")), ("g2", json!(true)), ("g3", json!({"k": "v"}))]
}

fn alt_gs() -> [(&'static str, J); 5] {
    [
        ("g0", json!(19.5)),
        ("g1", json!("night")),
        ("g2", json!(false)),
        ("g3", json!({"k": "other"})),
        ("extra_gs", json!(123)),
    ]
}

fn baseline_fs() -> [(&'static str, J); 4] {
    [("f0", json!(1.0)), ("f1", json!("idle")), ("f2", json!(false)), ("f3", json!(10))]
}

fn alt_fs() -> [(&'static str, J); 5] {
    [("f0", json!(88.0)), ("f1", json!("hover")), ("f2", json!(true)), ("f3", json!(-5)), ("extra_fs", json!(true))]
}

struct ContextData {
    feature: Feature,
    feature_state: Object,
    global_state: GlobalState,
    images: Vec<String>,
    script_supported: bool,
    zoom: f64,
    pitch: f64,
    bearing: f64,
    distance_from_camera: f64,
    line_progress: f64,
    heatmap_density: f64,
    elevation: f64,
    accumulated: Value,
    shape: Shape,
}

impl ContextData {
    fn baseline() -> Self {
        let props = Arc::new(make_object(&baseline_props()));
        // Point inside the test polygon [0,0]-[10,10] at canonical tile 0/0/0 (world extent 8192).
        let feature =
            Feature::new(Properties::Object(props)).with_id(Value::Number(1.0)).with_geometry_type(GeometryType::Point);
        let gs_map: serde_json::Map<String, J> = baseline_gs().into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        Self {
            shape: Shape::new(&feature, CanonicalTileId { z: 0, x: 0, y: 0 }, vec![vec![[4150., 4050.]]]),
            feature,
            feature_state: make_object(&baseline_fs()),
            global_state: GlobalState::from_values(&J::Object(gs_map)).unwrap(),
            images: vec!["img_a".into()],
            script_supported: true,
            zoom: 5.0,
            pitch: 15.0,
            bearing: 20.0,
            distance_from_camera: 1.0,
            line_progress: 0.25,
            heatmap_density: 0.3,
            elevation: 100.0,
            accumulated: Value::Number(4.0),
        }
    }

    /// Perturb every input dimension and every key *not* required by `(deps, prop_keys, fs_keys, gs_keys)`.
    fn perturbed_outside(
        deps: D,
        prop_keys: &PropertyKeys,
        fs_keys: &PropertyKeys,
        gs_keys: &BTreeSet<String>,
    ) -> Self {
        let base = Self::baseline();

        // Feature properties: keep only declared keys if FEATURE_PROPERTIES is set.
        let props_obj = if !deps.contains(D::FEATURE_PROPERTIES) {
            make_object(&alt_props())
        } else {
            match prop_keys {
                PropertyKeys::All => make_object(&baseline_props()),
                PropertyKeys::Known(known) => {
                    let mut obj = Object::default();
                    for (k, v) in baseline_props() {
                        if known.contains(k) {
                            obj.insert(Arc::from(k), Value::from_json(&v));
                        }
                    }
                    for (k, v) in alt_props() {
                        if !known.contains(k) {
                            obj.insert(Arc::from(k), Value::from_json(&v));
                        }
                    }
                    obj
                }
            }
        };

        // Feature state: keep only declared keys if FEATURE_STATE is set.
        let fs_obj = if !deps.contains(D::FEATURE_STATE) {
            make_object(&alt_fs())
        } else {
            match fs_keys {
                PropertyKeys::All => make_object(&baseline_fs()),
                PropertyKeys::Known(known) => {
                    let mut obj = Object::default();
                    for (k, v) in baseline_fs() {
                        if known.contains(k) {
                            obj.insert(Arc::from(k), Value::from_json(&v));
                        }
                    }
                    for (k, v) in alt_fs() {
                        if !known.contains(k) {
                            obj.insert(Arc::from(k), Value::from_json(&v));
                        }
                    }
                    obj
                }
            }
        };

        // Global state: keep only declared keys if GLOBAL_STATE is set.
        let gs_map: serde_json::Map<String, J> = if !deps.contains(D::GLOBAL_STATE) {
            alt_gs().into_iter().map(|(k, v)| (k.to_string(), v)).collect()
        } else {
            let mut map = serde_json::Map::new();
            for (k, v) in baseline_gs() {
                if gs_keys.contains(k) {
                    map.insert(k.to_string(), v);
                }
            }
            for (k, v) in alt_gs() {
                if !gs_keys.contains(k) {
                    map.insert(k.to_string(), v);
                }
            }
            map
        };

        let id = if deps.contains(D::FEATURE_ID) {
            base.feature.id.clone().unwrap()
        } else {
            Value::String(Arc::from("other-id"))
        };

        let geom_type = if deps.contains(D::GEOMETRY_TYPE) || deps.contains(D::GEOMETRY) {
            GeometryType::Point
        } else {
            GeometryType::Polygon
        };

        let (geom, canonical) = if deps.contains(D::GEOMETRY) {
            (base.shape.paths, base.shape.tile)
        } else {
            // Far outside the test polygon and on a different tile.
            (vec![vec![[500.0, 500.0]]], CanonicalTileId { z: 4, x: 1, y: 1 })
        };

        let feature = Feature::new(Properties::Object(Arc::new(props_obj))).with_id(id).with_geometry_type(geom_type);

        Self {
            feature,
            feature_state: fs_obj,
            global_state: GlobalState::from_values(&J::Object(gs_map)).unwrap(),
            images: if deps.contains(D::AVAILABLE_IMAGES) { base.images } else { vec!["img_b".into()] },
            script_supported: if deps.contains(D::SUPPORTED_SCRIPT) { base.script_supported } else { false },
            zoom: if deps.contains(D::ZOOM) { base.zoom } else { 16.5 },
            pitch: if deps.contains(D::PITCH) { base.pitch } else { 58.0 },
            bearing: if deps.contains(D::BEARING) { base.bearing } else { -120.0 },
            distance_from_camera: if deps.contains(D::DISTANCE_FROM_CAMERA) { base.distance_from_camera } else { 3.75 },
            line_progress: if deps.contains(D::LINE_PROGRESS) { base.line_progress } else { 0.85 },
            heatmap_density: if deps.contains(D::HEATMAP_DENSITY) { base.heatmap_density } else { 0.92 },
            elevation: if deps.contains(D::ELEVATION) { base.elevation } else { 3776.0 },
            accumulated: if deps.contains(D::ACCUMULATED) { base.accumulated } else { Value::Number(999.0) },
            shape: Shape { kind: Some(geom_type), tile: canonical, paths: geom },
        }
    }

    fn eval_with<R>(&self, f: impl FnOnce(&EvalContext<'_>, &ml_style_vm::spatial::SpatialRow<'_>) -> R) -> R {
        let supported = self.script_supported;
        let check = move |_: &str| supported;
        let env = Environment::new(
            Globals::at_zoom(self.zoom)
                .with_pitch(self.pitch)
                .with_bearing(self.bearing)
                .with_distance_from_camera(self.distance_from_camera)
                .with_global_state(self.global_state.clone()),
        )
        .with_available_images(&self.images)
        .with_supported_script(&check);
        let ctx = env
            .context()
            .with_feature_and_state(&self.feature, &self.feature_state)
            .with_line_progress(self.line_progress)
            .with_heatmap_density(self.heatmap_density)
            .with_elevation(self.elevation)
            .with_accumulated(self.accumulated.clone());
        f(&ctx, &self.shape.row())
    }
}

// ---------------------------------------------------------------------------
// Expression & style generators covering all 16 Dependencies bits
// ---------------------------------------------------------------------------

fn test_polygon() -> J {
    json!({"type": "Polygon", "coordinates": [[[0, 0], [10, 0], [10, 10], [0, 10], [0, 0]]]})
}

fn prop_key() -> impl Strategy<Value = &'static str> {
    prop::sample::select(&PROP_KEYS[..])
}

fn gs_key() -> impl Strategy<Value = &'static str> {
    prop::sample::select(&GS_KEYS[..])
}

fn fs_key() -> impl Strategy<Value = &'static str> {
    prop::sample::select(&FS_KEYS[..])
}

fn any_expr() -> impl Strategy<Value = J> {
    let leaf = prop_oneof![
        // Constants
        Just(json!(0)),
        Just(json!(1.5)),
        Just(json!(-2.0)),
        Just(json!(true)),
        Just(json!(false)),
        Just(json!("road")),
        Just(json!("img_a")),
        Just(json!(["literal", {"a": 1, "b": "x"}])),
        // Environment inputs (6 bits)
        Just(json!(["zoom"])),
        gs_key().prop_map(|k| json!(["global-state", k])),
        prop_oneof![Just("img_a"), Just("img_b")].prop_map(|name| json!(["image", name])),
        Just(json!(["is-supported-script", "مرحبا"])),
        Just(json!(["pitch"])),
        Just(json!(["bearing"])),
        // Feature inputs (5 bits)
        prop_key().prop_map(|k| json!(["get", k])),
        prop_key().prop_map(|k| json!(["has", k])),
        Just(json!(["get", ["string", ["get", "dyn_key"], "p0"]])),
        Just(json!(["has", ["string", ["get", "dyn_key"], "p0"]])),
        Just(json!(["properties"])),
        Just(json!(["id"])),
        fs_key().prop_map(|k| json!(["feature-state", k])),
        Just(json!(["feature-state", ["string", ["get", "dyn_key"], "f0"]])),
        Just(json!(["geometry-type"])),
        Just(json!(["within", test_polygon()])),
        Just(json!(["distance", test_polygon()])),
        // Sample inputs (5 bits)
        Just(json!(["line-progress"])),
        Just(json!(["heatmap-density"])),
        Just(json!(["elevation"])),
        Just(json!(["accumulated"])),
        Just(json!(["distance-from-camera"])),
        // Explicit-object get/has (must NOT introduce FEATURE_PROPERTIES unless the object itself reads them)
        Just(json!(["get", "a", ["literal", {"a": 7}]])),
        Just(json!(["has", "a", ["literal", {"a": 7}]])),
        gs_key().prop_map(|k| json!(["get", "k", ["object", ["global-state", k], ["literal", {}]]])),
        prop_key().prop_map(|k| json!(["get", "nested", ["object", ["get", k], ["literal", {}]]])),
    ];

    leaf.prop_recursive(3, 24, 3, |inner| {
        prop_oneof![
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["+", ["to-number", a, 0], ["to-number", b, 0]])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["==", a, b])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["coalesce", a, b, 0])),
            (inner.clone(), inner.clone(), inner.clone()).prop_map(|(c, t, f)| json!([
                "case",
                ["to-boolean", c],
                t,
                f
            ])),
            (inner.clone(), inner.clone(), inner.clone())
                .prop_map(|(s, a, b)| { json!(["match", ["to-string", s], ["road", "day"], a, "1", b, "fallback"]) }),
            (inner.clone(), inner.clone())
                .prop_map(|(bind, body)| { json!(["let", "x", bind, ["coalesce", ["var", "x"], body]]) }),
            // Unused let binding: analysis includes bindings, so perturbation must still preserve equivalence.
            (inner.clone(), inner.clone()).prop_map(|(unused, body)| json!(["let", "unused", unused, body])),
            (inner.clone(), inner.clone())
                .prop_map(|(lo, hi)| { json!(["step", ["to-number", lo, 0], "low", 5, ["to-string", hi]]) }),
            (inner.clone(), inner.clone())
                .prop_map(|(a, b)| { json!(["format", ["to-string", a], {"font-scale": 1.2}, ["to-string", b], {}]) }),
            inner.clone().prop_map(|a| json!(["!", ["to-boolean", a]])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["all", ["to-boolean", a], ["to-boolean", b]])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["any", ["to-boolean", a], ["to-boolean", b]])),
            (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["in", ["to-string", a], ["to-string", b]])),
        ]
    })
}

fn filter_expr() -> impl Strategy<Value = J> {
    let legacy_leaf = prop_oneof![
        prop_key().prop_map(|k| json!(["==", k, "road"])),
        prop_key().prop_map(|k| json!(["!=", k, 3.5])),
        prop_key().prop_map(|k| json!([">=", k, 1.0])),
        prop_key().prop_map(|k| json!(["in", k, "road", "path"])),
        prop_key().prop_map(|k| json!(["!in", k, "water"])),
        prop_key().prop_map(|k| json!(["has", k])),
        prop_key().prop_map(|k| json!(["!has", k])),
        Just(json!(["==", "$type", "Point"])),
        Just(json!(["!=", "$type", "Polygon"])),
        Just(json!(["==", "$id", 1])),
        Just(json!(["in", "$id", 1, 2])),
    ];
    let modern_leaf = prop_oneof![
        prop_key().prop_map(|k| json!(["==", ["get", k], "road"])),
        prop_key().prop_map(|k| json!(["has", k])),
        gs_key().prop_map(|k| json!(["==", ["global-state", k], "day"])),
        Just(json!(["==", ["geometry-type"], "Point"])),
        Just(json!(["==", ["id"], 1])),
        Just(json!([">", ["zoom"], 3])),
        Just(json!([">", ["pitch"], 10])),
        Just(json!(["<", ["bearing"], 45])),
        Just(json!([">", ["distance-from-camera"], 0.5])),
        Just(json!(["within", test_polygon()])),
        Just(json!(["has", ["string", ["get", "dyn_key"], "p0"]])),
        Just(json!(["==", ["get", "a", ["literal", {"a": 1}]], 1])),
    ];
    prop_oneof![
        legacy_leaf.clone().prop_recursive(2, 12, 3, |inner| {
            prop_oneof![
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["all", a, b])),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["any", a, b])),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["none", a, b])),
            ]
        }),
        modern_leaf.prop_recursive(2, 12, 3, |inner| {
            prop_oneof![
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["all", a, b])),
                (inner.clone(), inner.clone()).prop_map(|(a, b)| json!(["any", a, b])),
                inner.clone().prop_map(|a| json!(["!", a])),
            ]
        }),
    ]
}

// ---------------------------------------------------------------------------
// 1. Expression non-interference (Dependencies + PropertyKeys + State keys + Scope)
// ---------------------------------------------------------------------------

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn expression_dependencies_and_key_sets_noninterference(expr_json in any_expr()) {
        let bound_gs = GlobalState::from_values(&json!({"g0": 2.0, "g1": "day"})).unwrap();
        for binding in [None, Some(&bound_gs)] {
            let Ok(compiled) = compile_expression(&expr_json, &J::Null, binding) else {
                continue;
            };
            let deps = compiled.dependencies();
            let prop_keys = compiled.property_keys();
            let fs_keys = compiled.feature_state_keys();
            let gs_keys = compiled.global_state_keys();

            let base = ContextData::baseline();
            let perturbed = ContextData::perturbed_outside(deps, &prop_keys, &fs_keys, &gs_keys);

            let r_base = base.eval_with(|ctx,row| compiled.try_evaluate_spatial(ctx,row));
            let r_pert = perturbed.eval_with(|ctx,row| compiled.try_evaluate_spatial(ctx,row));
            prop_assert!(
                eval_result_bit_eq(&r_base, &r_pert),
                "non-interference violated for {expr_json}\ndeps={deps:?}\nprop_keys={prop_keys:?}\nfs_keys={fs_keys:?}\ngs_keys={gs_keys:?}\nbase={r_base:?}\npert={r_pert:?}"
            );

            // Scope soundness: everything narrower than `deps.scope()` must not affect evaluation.
            let scope_deps = match deps.scope() {
                Scope::Constant => D::default(),
                Scope::Environment => D::ENVIRONMENT_INPUTS,
                Scope::Feature => D::ENVIRONMENT_INPUTS | D::FEATURE_INPUTS,
                Scope::Sample => D::ENVIRONMENT_INPUTS | D::FEATURE_INPUTS | D::SAMPLE_INPUTS,
            };
            let all_gs: BTreeSet<String> = GS_KEYS.iter().map(|s| (*s).to_string()).collect();
            let scope_pert = ContextData::perturbed_outside(
                scope_deps,
                &PropertyKeys::All,
                &PropertyKeys::All,
                &all_gs,
            );
            let r_scope = scope_pert.eval_with(|ctx,row| compiled.try_evaluate_spatial(ctx,row));
            prop_assert!(
                eval_result_bit_eq(&r_base, &r_scope),
                "scope {:?} violated for {expr_json}\ndeps={deps:?}\nbase={r_base:?}\nscope_pert={r_scope:?}",
                deps.scope()
            );
        }
    }

    #[test]
    fn filter_dependencies_and_property_keys_noninterference(filter_json in filter_expr()) {
        let Ok(compiled) = compile_filter(&filter_json, None) else {
            return Ok(());
        };
        let deps = compiled.dependencies();
        let prop_keys = compiled.property_keys();
        let fs_keys = compiled.feature_state_keys();
        let gs_keys = compiled.global_state_keys();

        let base = ContextData::baseline();
        let perturbed = ContextData::perturbed_outside(deps, &prop_keys, &fs_keys, &gs_keys);

        let r_base = base.eval_with(|ctx,row| compiled.try_evaluate_spatial(ctx,row));
        let r_pert = perturbed.eval_with(|ctx,row| compiled.try_evaluate_spatial(ctx,row));
        prop_assert!(
            eval_result_bit_eq(&r_base, &r_pert),
            "filter non-interference violated for {filter_json}\ndeps={deps:?}\nprop_keys={prop_keys:?}\nbase={r_base:?}\npert={r_pert:?}"
        );

        // If `filter_inputs()` reports fixed inputs, perturbing every other property, ID,
        // feature-state, geometry coordinates, and (if !geometry_type) geometry type must not change the result.
        if let Some(fi) = compiled.filter_inputs() {
            let fi_prop_keys = PropertyKeys::Known(fi.properties.iter().map(|s| s.to_string()).collect());
            let mut fi_deps = D::ZOOM | D::GLOBAL_STATE | D::PITCH | D::BEARING | D::DISTANCE_FROM_CAMERA;
            if !fi.properties.is_empty() {
                fi_deps = fi_deps | D::FEATURE_PROPERTIES;
            }
            if fi.geometry_type {
                fi_deps = fi_deps | D::GEOMETRY_TYPE;
            }
            let all_gs: BTreeSet<String> = GS_KEYS.iter().map(|s| (*s).to_string()).collect();
            let fi_pert = ContextData::perturbed_outside(
                fi_deps,
                &fi_prop_keys,
                &PropertyKeys::Known(BTreeSet::new()),
                &all_gs,
            );
            let r_fi = fi_pert.eval_with(|ctx,row| compiled.try_evaluate_spatial(ctx,row));
            prop_assert!(
                eval_result_bit_eq(&r_base, &r_fi),
                "filter_inputs non-interference violated for {filter_json}\nbase={r_base:?}\nfi_pert={r_fi:?}"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 2. Layer-level `global_state_keys`, `feature_state_keys`, and `property_keys`
// ---------------------------------------------------------------------------

fn paint_num_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(json!(2.0)),
        prop_key().prop_map(|k| json!(["number", ["get", k], 1.0])),
        gs_key().prop_map(|k| json!(["number", ["global-state", k], 1.0])),
        fs_key().prop_map(|k| json!(["number", ["feature-state", k], 1.0])),
        (gs_key(), fs_key()).prop_map(|(g, f)| {
            json!(["case", ["boolean", ["feature-state", f], false], ["number", ["global-state", g], 4.0], 1.0])
        }),
        prop_key().prop_map(|k| json!({"property": k, "type": "identity", "default": 1.0})),
        Just(json!(["number", ["feature-state", ["string", ["get", "dyn_key"], "f0"]], 1.0])),
    ]
}

fn visibility_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(json!("visible")),
        Just(json!("none")),
        gs_key().prop_map(|k| json!(["case", ["==", ["global-state", k], "day"], "visible", "none"])),
    ]
}

fn text_field_decl() -> impl Strategy<Value = J> {
    prop_oneof![
        prop_key().prop_map(|k| json!(format!("{{{k}}}"))),
        (prop_key(), gs_key()).prop_map(|(p, g)| {
            json!(["concat", ["to-string", ["get", p]], ":", ["to-string", ["global-state", g]]])
        }),
        Just(json!({"stops": [[0, "{p0}"], [10, "{p1}"]]})),
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(150))]

    #[test]
    fn layer_key_sets_and_token_substitution_noninterference(
        filter in filter_expr(),
        vis in visibility_expr(),
        text_field in text_field_decl(),
        text_opacity in paint_num_expr(),
        halo_width in paint_num_expr(),
    ) {
        let style_json = json!({
            "version": 8,
            "state": {
                "g0": {"default": 2.0},
                "g1": {"default": "day"},
                "g2": {"default": true},
                "g3": {"default": {"k": "v"}}
            },
            "layers": [{
                "id": "lbl",
                "type": "symbol",
                "source": "v",
                "source-layer": "poi",
                "filter": filter,
                "layout": {
                    "visibility": vis,
                    "text-field": text_field
                },
                "paint": {
                    "text-opacity": text_opacity,
                    "text-halo-width": halo_width
                }
            }]
        });
        let style = Style::parse_lenient(style_json);
        let layer = &style.layers()[0];
        let base = ContextData::baseline();
        let all_gs: BTreeSet<String> = GS_KEYS.iter().map(|s| (*s).to_string()).collect();

        // 2a. Layer::property_keys() covers filter, layout, paint, AND `{token}` substitution.
        let l_prop_keys = layer.property_keys();
        let prop_pert = ContextData::perturbed_outside(
            D::ENVIRONMENT_INPUTS | D::FEATURE_INPUTS | D::SAMPLE_INPUTS,
            &l_prop_keys,
            &PropertyKeys::All,
            &all_gs,
        );
        if let Some(f) = layer.filter() {
            let a = base.eval_with(|c,row| f.evaluate_spatial(c,row));
            let b = prop_pert.eval_with(|c,row| f.evaluate_spatial(c,row));
            prop_assert!(value_bit_eq(&a, &b), "layer property_keys filter mismatch");
        }
        for (name, _) in layer.layout_properties().declarations() {
            let a = base.eval_with(|c,row| layer.layout(name).evaluate_spatial(c,row));
            let b = prop_pert.eval_with(|c,row| layer.layout(name).evaluate_spatial(c,row));
            prop_assert!(value_bit_eq(&a, &b), "layer property_keys layout({name}) mismatch");
            if name == "text-field" && layer.layout_properties().resolves_tokens(Layout::TextField) {
                let s_a = resolve_tokens(&base.feature.properties, &a.to_js_string());
                let s_b = resolve_tokens(&prop_pert.feature.properties, &b.to_js_string());
                prop_assert_eq!(s_a, s_b, "layer property_keys token substitution mismatch");
            }
        }
        for (name, _) in layer.paint_properties().declarations() {
            let a = base.eval_with(|c,row| layer.paint(name).evaluate_spatial(c,row));
            let b = prop_pert.eval_with(|c,row| layer.paint(name).evaluate_spatial(c,row));
            prop_assert!(value_bit_eq(&a, &b), "layer property_keys paint({name}) mismatch");
        }

        // 2b. Layer::feature_state_keys() covers all paint properties.
        let l_fs_keys = layer.feature_state_keys();
        let fs_pert = ContextData::perturbed_outside(
            D::ENVIRONMENT_INPUTS | D::FEATURE_INPUTS | D::SAMPLE_INPUTS,
            &PropertyKeys::All,
            &l_fs_keys,
            &all_gs,
        );
        for (name, _) in layer.paint_properties().declarations() {
            let a = base.eval_with(|c,row| layer.paint(name).evaluate_spatial(c,row));
            let b = fs_pert.eval_with(|c,row| layer.paint(name).evaluate_spatial(c,row));
            prop_assert!(value_bit_eq(&a, &b), "layer feature_state_keys paint({name}) mismatch");
        }

        // 2c. Layer::global_state_keys() partitions filter / visibility / layout / paint accurately.
        if let Some(l_gs) = layer.global_state_keys() {
            let gs_pert = |keys: &BTreeSet<String>| {
                ContextData::perturbed_outside(
                    D::ENVIRONMENT_INPUTS | D::FEATURE_INPUTS | D::SAMPLE_INPUTS,
                    &PropertyKeys::All,
                    &PropertyKeys::All,
                    keys,
                )
            };
            if let Some(f) = layer.filter() {
                let p = gs_pert(&l_gs.filter);
                prop_assert!(value_bit_eq(&base.eval_with(|c,row| f.evaluate_spatial(c,row)), &p.eval_with(|c,row| f.evaluate_spatial(c,row))));
            }
            let p_vis = gs_pert(&l_gs.visibility);
            prop_assert!(value_bit_eq(
                &base.eval_with(|c,row| layer.layout("visibility").evaluate_spatial(c,row)),
                &p_vis.eval_with(|c,row| layer.layout("visibility").evaluate_spatial(c,row)),
            ));
            let p_lay = gs_pert(&l_gs.layout);
            for (name, _) in layer.layout_properties().declarations() {
                if name != "visibility" {
                    prop_assert!(value_bit_eq(
                        &base.eval_with(|c,row| layer.layout(name).evaluate_spatial(c,row)),
                        &p_lay.eval_with(|c,row| layer.layout(name).evaluate_spatial(c,row)),
                    ));
                }
            }
            let p_paint = gs_pert(&l_gs.paint);
            for (name, _) in layer.paint_properties().declarations() {
                prop_assert!(value_bit_eq(
                    &base.eval_with(|c,row| layer.paint(name).evaluate_spatial(c,row)),
                    &p_paint.eval_with(|c,row| layer.paint(name).evaluate_spatial(c,row)),
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 3. `style::optimize` semantic preservation & dependency monotonicity
// ---------------------------------------------------------------------------

fn optimizable_num_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        Just(json!(["+", 1, 2])),
        Just(json!(["-", 5, 5])),
        Just(json!(["*", 2, ["+", 1, 3]])),
        prop_key().prop_map(|k| json!(["match", ["get", k], "road", 2, "path", 2, "water", 4, 1])),
        (prop_key(), gs_key()).prop_map(|(p, g)| {
            json!(["case", ["==", 1, 1], ["number", ["get", p], 1], ["number", ["global-state", g], 2]])
        }),
        (prop_key(), fs_key()).prop_map(|(p, f)| {
            json!([
                "let",
                "base",
                ["+", 1, 1],
                [
                    "case",
                    ["boolean", ["feature-state", f], false],
                    ["+", ["var", "base"], ["number", ["get", p], 0]],
                    ["var", "base"]
                ]
            ])
        }),
        Just(json!(["interpolate", ["linear"], ["zoom"], 0, ["+", 1, 1], 10, ["*", 2, 4]])),
        Just(json!(["coalesce", ["/", 1, 2], ["number", ["get", "p0"], 1]])),
    ]
}

fn optimizable_color_expr() -> impl Strategy<Value = J> {
    prop_oneof![
        prop_key().prop_map(|k| json!(["match", ["get", k], "road", "red", "path", "red", "blue"])),
        gs_key().prop_map(|g| json!(["case", ["==", 2, 3], ["to-color", ["global-state", g], "green"], "red"])),
        Just(json!(["case", ["boolean", ["feature-state", "f2"], false], "#00ff00", "#ff0000"])),
    ]
}

fn check_prop_monotonicity(
    label: &str,
    before: &PropertyValue,
    after: &PropertyValue,
    contexts: &[ContextData],
) -> Result<(), proptest::test_runner::TestCaseError> {
    let d_before = before.dependencies();
    let d_after = after.dependencies();
    prop_assert!(d_before.contains(d_after), "{label}: optimize widened Dependencies from {d_before:?} to {d_after:?}");
    prop_assert!(
        d_after.scope() <= d_before.scope(),
        "{label}: optimize widened Scope from {:?} to {:?}",
        d_before.scope(),
        d_after.scope()
    );
    prop_assert!(
        key_set_subset(&after.property_keys(), &before.property_keys()),
        "{label}: optimize widened property_keys from {:?} to {:?}",
        before.property_keys(),
        after.property_keys()
    );
    prop_assert!(
        key_set_subset(&after.feature_state_keys(), &before.feature_state_keys()),
        "{label}: optimize widened feature_state_keys from {:?} to {:?}",
        before.feature_state_keys(),
        after.feature_state_keys()
    );
    prop_assert!(
        after.global_state_keys().is_subset(&before.global_state_keys()),
        "{label}: optimize widened global_state_keys from {:?} to {:?}",
        before.global_state_keys(),
        after.global_state_keys()
    );
    for ctx_data in contexts {
        let va = ctx_data.eval_with(|c, row| before.evaluate_spatial(c, row));
        let vb = ctx_data.eval_with(|c, row| after.evaluate_spatial(c, row));
        prop_assert!(value_bit_eq(&va, &vb), "{label}: optimize changed value from {va:?} to {vb:?}");
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(150))]

    #[test]
    fn style_optimize_preserves_semantics_and_never_widens_dependencies(
        filter in filter_expr(),
        vis in visibility_expr(),
        width in optimizable_num_expr(),
        opacity in optimizable_num_expr(),
        color in optimizable_color_expr(),
    ) {
        let original = json!({
            "version": 8,
            "state": {
                "g0": {"default": 2.0},
                "g1": {"default": "day"},
                "g2": {"default": true},
                "g3": {"default": {"k": "v"}}
            },
            "layers": [
                {
                    "id": "roads",
                    "type": "line",
                    "source": "v",
                    "source-layer": "transportation",
                    "filter": filter,
                    "layout": {"visibility": vis, "line-cap": "round"},
                    "paint": {
                        "line-width": width,
                        "line-opacity": opacity,
                        "line-color": color
                    }
                },
                {
                    "id": "roads-copy",
                    "ref": "roads",
                    "paint": {
                        "line-width": width,
                        "line-color": color
                    }
                }
            ]
        });

        let mut optimized = original.clone();
        optimize(&mut optimized);
        let once = optimized.clone();
        prop_assert_eq!(optimize(&mut optimized), 0, "optimize must be idempotent");
        prop_assert_eq!(&once, &optimized);

        let before = Style::parse_lenient(original);
        let after = Style::parse_lenient(optimized);
        prop_assert_eq!(before.layers().len(), after.layers().len());

        let all_gs: BTreeSet<String> = GS_KEYS.iter().map(|s| (*s).to_string()).collect();
        let contexts = [
            ContextData::baseline(),
            ContextData::perturbed_outside(D::default(), &PropertyKeys::Known(BTreeSet::new()), &PropertyKeys::Known(BTreeSet::new()), &BTreeSet::new()),
            ContextData::perturbed_outside(D::ZOOM | D::GLOBAL_STATE, &PropertyKeys::Known(BTreeSet::new()), &PropertyKeys::Known(BTreeSet::new()), &all_gs),
        ];

        for (lb, la) in before.layers().iter().zip(after.layers()) {
            // Filter dependency & key monotonicity + equivalence.
            match (lb.filter(), la.filter()) {
                (Some(fb), Some(fa)) => {
                    prop_assert!(
                        fb.dependencies().contains(fa.dependencies()),
                        "filter optimize widened deps from {:?} to {:?}",
                        fb.dependencies(),
                        fa.dependencies()
                    );
                    prop_assert!(key_set_subset(&fa.property_keys(), &fb.property_keys()));
                    prop_assert!(key_set_subset(&fa.feature_state_keys(), &fb.feature_state_keys()));
                    prop_assert!(fa.global_state_keys().is_subset(&fb.global_state_keys()));
                    for ctx_data in &contexts {
                        let va = ctx_data.eval_with(|c,row| fb.evaluate_spatial(c,row));
                        let vb = ctx_data.eval_with(|c,row| fa.evaluate_spatial(c,row));
                        prop_assert!(value_bit_eq(&va, &vb), "filter optimize changed value {va:?} -> {vb:?}");
                    }
                }
                (None, None) => {}
                (Some(fb), None) => {
                    // Removing a tautological filter is only valid if it always evaluates to true.
                    for ctx_data in &contexts {
                        prop_assert!(ctx_data.eval_with(|c,row| fb.evaluate_spatial(c,row)).is_truthy());
                    }
                }
                (None, Some(_)) => prop_assert!(false, "optimize introduced a filter where none existed"),
            }

            // Layer-level aggregate monotonicity.
            prop_assert!(key_set_subset(&la.property_keys(), &lb.property_keys()));
            prop_assert!(key_set_subset(&la.feature_state_keys(), &lb.feature_state_keys()));
            if let (Some(gb), Some(ga)) = (lb.global_state_keys(), la.global_state_keys()) {
                prop_assert!(ga.filter.is_subset(&gb.filter));
                prop_assert!(ga.visibility.is_subset(&gb.visibility));
                prop_assert!(ga.layout.is_subset(&gb.layout));
                prop_assert!(ga.paint.is_subset(&gb.paint));
            }

            // Per-property monotonicity + semantic equivalence.
            for (name, _) in lb.layout_properties().declarations() {
                check_prop_monotonicity(&format!("layout({name})"), lb.layout(name), la.layout(name), &contexts)?;
            }
            for (name, _) in lb.paint_properties().declarations() {
                check_prop_monotonicity(&format!("paint({name})"), lb.paint(name), la.paint(name), &contexts)?;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// 4. Non-vacuity guard: verify every single Dependencies bit is actually
//    exercised and discriminated by ContextData::perturbed_outside
// ---------------------------------------------------------------------------

#[test]
fn all_sixteen_dependency_bits_are_individually_sensitive() {
    let cases: &[(D, J)] = &[
        (D::FEATURE_PROPERTIES, json!(["get", "p0"])),
        (D::FEATURE_ID, json!(["id"])),
        (D::FEATURE_STATE, json!(["feature-state", "f0"])),
        (D::GEOMETRY_TYPE, json!(["geometry-type"])),
        (D::GEOMETRY, json!(["within", test_polygon()])),
        (D::ZOOM, json!(["zoom"])),
        (D::GLOBAL_STATE, json!(["global-state", "g0"])),
        (D::LINE_PROGRESS, json!(["line-progress"])),
        (D::HEATMAP_DENSITY, json!(["heatmap-density"])),
        (D::ELEVATION, json!(["elevation"])),
        (D::ACCUMULATED, json!(["accumulated"])),
        (D::AVAILABLE_IMAGES, json!(["image", "img_a"])),
        (D::SUPPORTED_SCRIPT, json!(["is-supported-script", "abc"])),
        (D::PITCH, json!(["pitch"])),
        (D::BEARING, json!(["bearing"])),
        (D::DISTANCE_FROM_CAMERA, json!(["distance-from-camera"])),
    ];

    let mut covered = D::default();
    let base = ContextData::baseline();
    let empty_keys = PropertyKeys::Known(BTreeSet::new());
    let empty_gs = BTreeSet::new();

    for (bit, expr_json) in cases {
        covered = covered | *bit;
        let compiled = compile_expression(expr_json, &J::Null, None).unwrap();
        let deps = compiled.dependencies();
        assert!(deps.contains(*bit), "{expr_json} did not report {bit:?} (got {deps:?})");

        // Perturbing everything *except* declared deps must preserve the exact result.
        let kept = ContextData::perturbed_outside(
            deps,
            &compiled.property_keys(),
            &compiled.feature_state_keys(),
            &compiled.global_state_keys(),
        );
        let r_base = base.eval_with(|c, row| compiled.try_evaluate_spatial(c, row));
        let r_kept = kept.eval_with(|c, row| compiled.try_evaluate_spatial(c, row));
        assert!(eval_result_bit_eq(&r_base, &r_kept), "non-interference failed for {bit:?}: {r_base:?} vs {r_kept:?}");

        // Perturbing *every* dimension (ignoring `deps`) must actually change the output,
        // proving the perturbation harness is non-vacuous for this bit.
        let dropped = ContextData::perturbed_outside(D::default(), &empty_keys, &empty_keys, &empty_gs);
        let r_dropped = dropped.eval_with(|c, row| compiled.try_evaluate_spatial(c, row));
        assert!(
            !eval_result_bit_eq(&r_base, &r_dropped),
            "perturbation harness was vacuous for {bit:?} ({expr_json}): both evaluated to {r_base:?}"
        );
    }

    assert_eq!(covered, D::ENVIRONMENT_INPUTS | D::FEATURE_INPUTS | D::SAMPLE_INPUTS);
}

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
