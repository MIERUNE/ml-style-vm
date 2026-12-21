//! Run style parsing, validation, linting, migration, optimization, and archive round-trips
//! over an external corpus of MapLibre GL JS `style.json` documents.
//!
//! Normal offline `cargo test` runs skip this test when `ML_GL_JS_STYLES` is unset.
//! Set `ML_GL_JS_STYLES_MIN` to fail if fewer than the expected number of valid JSON styles
//! are verified (for example to catch an incomplete cache).
//!
//! When `ML_STYLE_SPEC` is also set (pointing to an installed `@maplibre/maplibre-gl-style-spec`
//! package), `upstream_gl_js_style_corpus_differential` compares JS vs Rust validation acceptance
//! and evaluates every filter, layout, and paint property across 12 zoom/feature contexts against
//! both the live `Style` and its archive-restored copy.
use ml_style_vm::{
    CanonicalTileId, Environment, Feature, GeometryType, Properties, Value,
    style::{CompiledLayers, Key, Layout, Paint, Severity, Style, lint, migrate, optimize, validate},
};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::process::Command;

fn collect_styles(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|err| panic!("failed to read {}: {err}", dir.display()))
        .map(|entry| entry.unwrap_or_else(|err| panic!("failed to read entry in {}: {err}", dir.display())).path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_styles(&path, out);
        } else if path.file_name().and_then(|name| name.to_str()) == Some("style.json") {
            out.push(path);
        }
    }
}

fn required_min_styles() -> usize {
    match std::env::var("ML_GL_JS_STYLES_MIN") {
        Ok(raw) => {
            let n: usize = raw.parse().unwrap_or_else(|err| panic!("invalid ML_GL_JS_STYLES_MIN={raw:?}: {err}"));
            assert!(n > 0, "ML_GL_JS_STYLES_MIN must be greater than 0");
            n
        }
        Err(std::env::VarError::NotPresent) => 1,
        Err(err) => panic!("failed to read ML_GL_JS_STYLES_MIN: {err}"),
    }
}

#[test]
fn upstream_gl_js_style_corpus() {
    let Some(root) = std::env::var_os("ML_GL_JS_STYLES") else {
        return;
    };
    assert!(!root.is_empty(), "ML_GL_JS_STYLES must not be empty");
    let min_styles = required_min_styles();
    let root = PathBuf::from(root);
    let mut files = Vec::new();
    collect_styles(&root, &mut files);
    assert!(!files.is_empty(), "no style.json files found under {}", root.display());

    let mut parsed = 0usize;
    let mut skipped_invalid_json = 0usize;
    let mut migrated_styles = 0usize;
    let mut optimized_styles = 0usize;
    for path in &files {
        let raw =
            std::fs::read_to_string(path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let Ok(json) = serde_json::from_str::<Json>(&raw) else {
            skipped_invalid_json += 1;
            continue;
        };
        parsed += 1;

        let _ = validate(&json);
        let _ = lint(&json);

        let style = Style::parse_lenient(json.clone());
        let _ = style.layers().len();
        #[cfg(feature = "archive")]
        {
            use ml_style_vm::archive::Archive;
            let bytes = style
                .to_archive()
                .unwrap_or_else(|err| panic!("to_archive failed on {}: {err}", path.display()))
                .to_bytes()
                .unwrap_or_else(|err| panic!("to_bytes failed on {}: {err}", path.display()));
            let archive = Archive::from_bytes(&bytes)
                .unwrap_or_else(|err| panic!("from_bytes failed on {}: {err}", path.display()));
            let restored = Style::from_archive(archive)
                .unwrap_or_else(|err| panic!("from_archive failed on {}: {err}", path.display()));
            let original_ids: Vec<_> = style.layers().iter().map(|l| l.id()).collect();
            let restored_ids: Vec<_> = restored.layers().iter().map(|l| l.id()).collect();
            assert_eq!(original_ids, restored_ids, "archive layer mismatch on {}", path.display());
        }

        let mut migrated = json.clone();
        let first_migrate = migrate(&mut migrated);
        if first_migrate.converted_filters + first_migrate.converted_functions + first_migrate.converted_tokens > 0 {
            migrated_styles += 1;
        }
        let second = migrate(&mut migrated);
        assert_eq!(
            (second.converted_filters, second.converted_functions, second.converted_tokens),
            (0, 0, 0),
            "migrate not idempotent on {}",
            path.display(),
        );

        let mut optimized = json.clone();
        if optimize(&mut optimized) > 0 {
            optimized_styles += 1;
        }
        assert_eq!(optimize(&mut optimized), 0, "optimize not idempotent on {}", path.display());

        let sharing = |doc: &Json| {
            CompiledLayers::compile(doc)
                .0
                .into_iter()
                .map(|l| (l.id().to_owned(), l.layout_group_index(), l.layout_zoom_group_index()))
                .collect::<Vec<_>>()
        };
        assert_eq!(sharing(&json), sharing(&optimized), "optimize changed layout sharing on {}", path.display());
    }

    println!(
        "upstream_corpus: found={} parsed={} skipped_invalid_json={} migrated={} optimized={}",
        files.len(),
        parsed,
        skipped_invalid_json,
        migrated_styles,
        optimized_styles,
    );
    assert!(
        parsed >= min_styles,
        "verified {parsed} valid JSON styles under {} (found {}, skipped_invalid_json {}), expected at least {min_styles}",
        root.display(),
        files.len(),
        skipped_invalid_json,
    );
}

// Known intentional validation differences between MapLibre Style Spec JS and ml-style-vm
// on the pinned MapLibre GL JS v6.23.0 render/query corpus. Any new disagreement fails CI.
const KNOWN_JS_INVALID_RS_VALID: &[&str] = &[
    // Canvas sources are rejected in stylesheets by Style Spec JS ("Please use runtime APIs"),
    // while ml-style-vm intentionally accepts them for non-DOM / offline tooling.
    "render/tests/canvas/default/style.json",
    "render/tests/canvas/power-of-two/style.json",
    "render/tests/canvas/update/style.json",
    "render/tests/regressions/mapbox-gl-js#7302/style.json",
    // Mixed legacy + expression filter syntax emits an error in Style Spec JS but is accepted
    // leniently by ml-style-vm's filter compiler.
    "render/tests/filter/mixed-legacy-expression/style.json",
];

const KNOWN_RS_INVALID_JS_VALID: &[&str] = &[
    // Deliberately invalid inline GeoJSON fixture ("data": "invalid" with non-URL / invalid shape);
    // ml-style-vm validates inline GeoJSON objects more strictly than validateStyleMin.
    "render/tests/geojson/inline-invalid/style.json",
];

fn serialize_value(v: &Value, prop_name: &str, available: &[String]) -> Json {
    match (v, prop_name) {
        (Value::String(s), "text-field") => {
            return json!({"__type": "formatted", "sections": [{"text": s.as_ref(), "image": null, "scale": null, "fontStack": null, "textColor": null}]});
        }
        (
            Value::String(s),
            "icon-image" | "line-pattern" | "fill-pattern" | "background-pattern" | "fill-extrusion-pattern",
        ) => {
            let avail = available.iter().any(|a| a == s.as_ref());
            return json!({"__type": "resolvedImage", "name": s.as_ref(), "available": avail});
        }
        _ => {}
    }
    match v {
        Value::Null => Json::Null,
        Value::Bool(b) => Json::Bool(*b),
        Value::Number(n) => number_json(*n),
        Value::String(s) => Json::String(s.to_string()),
        Value::Color(c) => {
            let [r, g, b, a] = c.premultiplied_rgba();
            json!({"__type": "color", "rgba": [r, g, b, a]})
        }
        Value::Array(items) => Json::Array(items.iter().map(|x| serialize_value(x, "", available)).collect()),
        Value::Object(obj) => {
            let mut pairs: Vec<_> = obj.iter().collect();
            pairs.sort_by(|(a, _), (b, _)| a.as_ref().cmp(b.as_ref()));
            let mut map = serde_json::Map::new();
            for (k, val) in pairs {
                map.insert(k.to_string(), serialize_value(val, "", available));
            }
            Json::Object(map)
        }
        Value::Formatted(f) => {
            let sections: Vec<_> = f
                .sections
                .iter()
                .map(|s| {
                    json!({
                        "text": s.text,
                        "image": s.image.as_ref().map(|i| i.name.as_str()),
                        "scale": s.scale,
                        "fontStack": s.font_stack.as_deref(),
                        "textColor": s.text_color.as_ref().map(|c| {
                            let [r, g, b, a] = c.premultiplied_rgba();
                            json!({"__type": "color", "rgba": [r, g, b, a]})
                        }),
                    })
                })
                .collect();
            json!({"__type": "formatted", "sections": sections})
        }
        Value::ResolvedImage(img) => {
            json!({"__type": "resolvedImage", "name": img.name.as_str(), "available": img.available})
        }
        Value::Padding(p) => json!({"__type": "padding", "values": p.as_ref()}),
        Value::ColorArray(cs) => {
            let vals: Vec<_> = cs
                .iter()
                .map(|c| {
                    let [r, g, b, a] = c.premultiplied_rgba();
                    json!({"__type": "color", "rgba": [r, g, b, a]})
                })
                .collect();
            json!({"__type": "colorArray", "values": vals})
        }
        Value::NumberArray(ns) => {
            let vals: Vec<_> = ns.iter().map(|n| number_json(*n)).collect();
            json!({"__type": "numberArray", "values": vals})
        }
        Value::VariableAnchorOffsetCollection(v) => {
            let vals: Vec<_> = v.iter().map(|x| serialize_value(x, "", available)).collect();
            json!({"__type": "variableAnchorOffsetCollection", "values": vals})
        }
        Value::ProjectionDefinition(p) => json!({"__type": "projection", "raw": format!("{p:?}")}),
        _ => Json::String(format!("{v:?}")),
    }
}

/// JSON drops the sign of zero; keep it, along with non-finite numbers, as strings
/// (like `scripts/corpus-oracle.mjs`).
fn number_json(n: f64) -> Json {
    if n == 0.0 && n.is_sign_negative() {
        Json::String("-0".into())
    } else if n.is_finite() {
        serde_json::Number::from_f64(n).map(Json::Number).unwrap_or(Json::Null)
    } else {
        Json::String(n.to_string())
    }
}

/// How closely two serialized results agree. `Approx` and `Mismatch` fail; the counts are
/// printed so that any loosening is visible.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Agreement {
    Exact,
    /// Numbers within 4 units in the last place.
    Ulps,
    /// Numbers within a relative error of 1e-6 (or 1e-6 absolute).
    Approx,
    Mismatch,
}

fn ulps_apart(x: f64, y: f64) -> u64 {
    let key = |v: f64| {
        let b = v.to_bits() as i64;
        if b < 0 { i64::MIN - b } else { b }
    };
    key(x).abs_diff(key(y))
}

fn agreement(a: &Json, b: &Json) -> Agreement {
    agreement_within(a, b, 4)
}

/// Color channels may differ by up to 64 ULPs: Style Spec JS converts color spaces with
/// rounded decimal matrices, ml-style-vm with the CSS Color 4 rational ones. In oklch the
/// difference reaches 16 ULPs (relative 3.5e-15), far below one 8-bit step.
const COLOR_ULPS: u64 = 64;

fn agreement_within(a: &Json, b: &Json, max_ulps: u64) -> Agreement {
    match (a, b) {
        (Json::Number(x), Json::Number(y)) => match (x.as_f64(), y.as_f64()) {
            (Some(xf), Some(yf)) if xf == yf => Agreement::Exact,
            (Some(xf), Some(yf)) if ulps_apart(xf, yf) <= max_ulps => Agreement::Ulps,
            (Some(xf), Some(yf)) if (xf - yf).abs() <= 1e-6_f64.max(1e-6 * xf.abs().max(yf.abs())) => Agreement::Approx,
            _ => Agreement::Mismatch,
        },
        (Json::Array(xs), Json::Array(ys)) if xs.len() == ys.len() => {
            xs.iter().zip(ys).map(|(x, y)| agreement_within(x, y, max_ulps)).max().unwrap_or(Agreement::Exact)
        }
        (Json::Object(xs), Json::Object(ys)) if xs.len() == ys.len() => {
            let max_ulps = if xs.get("__type") == Some(&json!("color")) { COLOR_ULPS } else { max_ulps };
            xs.iter()
                .map(|(k, xv)| ys.get(k).map_or(Agreement::Mismatch, |yv| agreement_within(xv, yv, max_ulps)))
                .max()
                .unwrap_or(Agreement::Exact)
        }
        _ if a == b => Agreement::Exact,
        _ => Agreement::Mismatch,
    }
}

fn props_from_json(j: &Json) -> Properties {
    let Value::Object(obj) = Value::from_json(j) else { unreachable!() };
    Properties::Object(obj)
}

fn differential_features() -> Vec<Feature> {
    let mut f1 = Feature::new(props_from_json(&json!({
        "class": "primary", "name": "A", "rank": 2, "color": "#ff0000", "num": 1.5, "flag": true
    })));
    f1.geometry_type = Some(GeometryType::Point);
    f1.id = Some(Value::Number(1.0));

    let mut f2 = Feature::new(props_from_json(&json!({
        "class": "secondary", "name": "", "rank": 0, "num": -3, "flag": false
    })));
    f2.geometry_type = Some(GeometryType::LineString);
    f2.id = Some(Value::String("two".into()));

    let mut f3 = Feature::new(props_from_json(&json!({})));
    f3.geometry_type = Some(GeometryType::Polygon);

    // Edge values: null and negative-zero properties, numeric and boolean strings,
    // a translucent color string, a huge number, and an id beyond 2^53.
    let mut f4 = Feature::new(props_from_json(&json!({
        "class": null, "name": "Ä ö", "rank": -0.0, "num": "1.5", "color": "rgba(255,0,0,0.5)", "flag": "false", "big": 1e21
    })));
    f4.geometry_type = Some(GeometryType::Point);
    f4.id = Some(Value::Number(9007199254740993.0));

    vec![f1, f2, f3, f4]
}

#[test]
fn upstream_gl_js_style_corpus_differential() {
    let (Some(root), Some(spec)) = (std::env::var_os("ML_GL_JS_STYLES"), std::env::var_os("ML_STYLE_SPEC")) else {
        return;
    };
    assert!(!root.is_empty(), "ML_GL_JS_STYLES must not be empty");
    assert!(!spec.is_empty(), "ML_STYLE_SPEC must not be empty");
    let min_styles = required_min_styles();
    let root = PathBuf::from(root);

    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("scripts/corpus-oracle.mjs");
    let output = Command::new("node")
        .arg(&script)
        .arg(&spec)
        .arg(&root)
        .output()
        .unwrap_or_else(|err| panic!("failed to run {}: {err}", script.display()));
    assert!(
        output.status.success(),
        "corpus-oracle.mjs failed ({}):\n{}",
        output.status,
        String::from_utf8_lossy(&output.stderr),
    );

    let mut js_rows: BTreeMap<String, Json> = BTreeMap::new();
    for line in String::from_utf8(output.stdout).expect("UTF-8 oracle output").lines() {
        if line.is_empty() {
            continue;
        }
        let row: Json = serde_json::from_str(line).unwrap_or_else(|err| panic!("invalid oracle JSON: {err}"));
        let file = row["file"].as_str().expect("missing file key").to_owned();
        js_rows.insert(file, row);
    }
    assert!(js_rows.len() >= min_styles, "JS oracle produced {} styles, expected at least {min_styles}", js_rows.len(),);

    let zooms = [0.0f64, 2.5, 5.0, 10.0, 13.75, 14.0, 22.0];
    let features = differential_features();
    let state_obj = match Value::from_json(&json!({"hover": true, "color": "#00ff00", "opacity": 0.5})) {
        Value::Object(o) => o,
        _ => unreachable!(),
    };
    let canonical = CanonicalTileId { z: 10, x: 512, y: 384 };
    let available = vec!["icon-a".to_string(), "dot".to_string()];

    let mut both_valid = 0usize;
    let mut both_invalid = 0usize;
    let mut js_invalid_rs_valid = Vec::new();
    let mut rs_invalid_js_valid = Vec::new();
    let mut entries_checked = 0usize;
    let mut missing_layers = Vec::new();
    let mut eval_mismatches = Vec::new();
    let mut raw_mismatches = Vec::new();
    let mut unsupported: BTreeMap<String, usize> = BTreeMap::new();
    let mut result_agreement: BTreeMap<Agreement, usize> = BTreeMap::new();
    let mut raw_agreement: BTreeMap<Agreement, usize> = BTreeMap::new();
    #[cfg_attr(not(feature = "archive"), allow(unused_mut))]
    let mut archive_mismatches: Vec<String> = Vec::new();

    for (rel, js_row) in &js_rows {
        let path = root.join(rel);
        let raw =
            std::fs::read_to_string(&path).unwrap_or_else(|err| panic!("failed to read {}: {err}", path.display()));
        let doc: Json =
            serde_json::from_str(&raw).unwrap_or_else(|err| panic!("invalid JSON {}: {err}", path.display()));

        let js_valid = js_row["valid"].as_bool().expect("missing valid");
        let rs_errors: Vec<_> = validate(&doc).into_iter().filter(|d| d.severity == Severity::Error).collect();
        let rs_valid = rs_errors.is_empty();
        match (js_valid, rs_valid) {
            (true, true) => both_valid += 1,
            (false, false) => both_invalid += 1,
            (false, true) => js_invalid_rs_valid.push(rel.clone()),
            (true, false) => rs_invalid_js_valid.push((
                rel.clone(),
                rs_errors.iter().map(|d| format!("{}: {}", d.path, d.message)).collect::<Vec<_>>(),
            )),
        }

        let Some(raw_layers) = doc.get("layers").and_then(Json::as_array) else {
            continue;
        };
        let style = Style::parse_lenient(doc.clone());
        #[cfg(feature = "archive")]
        let restored = {
            use ml_style_vm::archive::Archive;
            let bytes = style.to_archive().unwrap().to_bytes().unwrap();
            Style::from_archive(Archive::from_bytes(&bytes).unwrap()).unwrap()
        };

        let mut layer_by_id = HashMap::new();
        for l in style.layers() {
            layer_by_id.entry(l.id()).or_insert(l);
        }
        #[cfg(feature = "archive")]
        let mut restored_by_id = HashMap::new();
        #[cfg(feature = "archive")]
        for l in restored.layers() {
            restored_by_id.entry(l.id()).or_insert(l);
        }

        for entry in js_row["entries"].as_array().expect("missing entries") {
            let li = entry["li"].as_u64().unwrap() as usize;
            let Some(id) = raw_layers.get(li).and_then(|l| l.get("id")).and_then(Json::as_str) else {
                missing_layers.push(format!("{rel} L{li}: missing layer id"));
                continue;
            };
            let Some(&layer) = layer_by_id.get(id) else {
                missing_layers.push(format!("{rel} L{li} ({id}): layer dropped by Rust Style::parse_lenient"));
                continue;
            };
            let kind = entry["kind"].as_str().unwrap();
            let expected = entry["results"].as_array().unwrap();

            // Results with defaults applied, and raw results (`try_evaluate`) for properties.
            // `None` for a property name ml-style-vm does not know: counted, not compared.
            let eval_layer = |l: &ml_style_vm::style::Layer| -> Option<(Vec<Json>, Vec<Json>)> {
                let mut out = Vec::with_capacity(zooms.len() * features.len());
                let mut raw = Vec::with_capacity(zooms.len() * features.len());
                let prop = match kind {
                    "filter" => {
                        let filter = l.filter().expect("compiled filter missing");
                        for &z in &zooms {
                            let env = Environment::at_zoom(z);
                            for feat in &features {
                                let mut ctx = env.context().with_feature(feat);
                                ctx.canonical = Some(canonical);
                                out.push(Json::Bool(filter.evaluate(&ctx).is_truthy()));
                            }
                        }
                        return Some((out, raw));
                    }
                    "layout" => {
                        let name = entry["name"].as_str().unwrap();
                        Layout::from_name(name)?;
                        l.layout(name)
                    }
                    "paint" => {
                        let name = entry["name"].as_str().unwrap();
                        Paint::from_name(name)?;
                        l.paint(name)
                    }
                    other => panic!("unknown entry kind: {other}"),
                };
                let name = entry["name"].as_str().unwrap();
                for &z in &zooms {
                    let env = Environment::at_zoom(z).with_available_images(&available);
                    for feat in &features {
                        let mut ctx = env.context().with_feature(feat).with_feature_state(&state_obj);
                        ctx.canonical = Some(canonical);
                        out.push(serialize_value(&prop.evaluate(&ctx), name, &available));
                        raw.push(match prop.try_evaluate(&ctx) {
                            Ok(Value::Null) => Json::Null,
                            Ok(v) => serialize_value(&v, name, &available),
                            Err(_) => json!({"__error": true}),
                        });
                    }
                }
                Some((out, raw))
            };

            let Some((actual, actual_raw)) = eval_layer(layer) else {
                *unsupported.entry(format!("{kind} {}", entry["name"].as_str().unwrap_or("?"))).or_default() += 1;
                continue;
            };
            entries_checked += 1;
            let label = format!("{rel} L{li} {kind} {:?}", entry["name"]);
            let a = agreement(&Json::Array(expected.clone()), &Json::Array(actual.clone()));
            *result_agreement.entry(a).or_default() += 1;
            if a >= Agreement::Approx {
                eval_mismatches.push(format!("{label} ({a:?}): js={expected:?} rs={actual:?}"));
            }
            if let Some(expected_raw) = entry.get("raw").and_then(Json::as_array) {
                let a = agreement(&Json::Array(expected_raw.clone()), &Json::Array(actual_raw.clone()));
                *raw_agreement.entry(a).or_default() += 1;
                if a >= Agreement::Approx {
                    raw_mismatches.push(format!("{label} ({a:?}): js={expected_raw:?} rs={actual_raw:?}"));
                }
            }

            #[cfg(feature = "archive")]
            {
                let restored_layer = restored_by_id
                    .get(id)
                    .unwrap_or_else(|| panic!("{rel} L{li} ({id}): layer missing after archive restore"));
                let restored_actual = eval_layer(restored_layer);
                if restored_actual.as_ref() != Some(&(actual.clone(), actual_raw.clone())) {
                    archive_mismatches.push(format!(
                        "{rel} L{li} {kind} {:?}: live={actual:?} restored={restored_actual:?}",
                        entry["name"]
                    ));
                }
            }
        }
    }

    println!(
        "upstream_corpus_diff: styles={} both_valid={} both_invalid={} js_invalid_rs_valid={} rs_invalid_js_valid={} entries={} evaluations={} eval_mismatches={} raw_mismatches={} archive_mismatches={}",
        js_rows.len(),
        both_valid,
        both_invalid,
        js_invalid_rs_valid.len(),
        rs_invalid_js_valid.len(),
        entries_checked,
        entries_checked * zooms.len() * features.len(),
        eval_mismatches.len(),
        raw_mismatches.len(),
        archive_mismatches.len(),
    );
    println!("upstream_corpus_diff: results agreement {result_agreement:?}; raw agreement {raw_agreement:?}");
    println!(
        "upstream_corpus_diff: not compared (unknown to ml-style-vm) {}: {unsupported:?}",
        unsupported.values().sum::<usize>()
    );
    let unexpected_js_invalid: Vec<_> =
        js_invalid_rs_valid.iter().filter(|f| !KNOWN_JS_INVALID_RS_VALID.contains(&f.as_str())).collect();
    let unexpected_rs_invalid: Vec<_> =
        rs_invalid_js_valid.iter().filter(|(f, _)| !KNOWN_RS_INVALID_JS_VALID.contains(&f.as_str())).collect();
    assert!(unexpected_js_invalid.is_empty(), "unexpected JS-invalid / Rust-valid styles: {unexpected_js_invalid:?}",);
    assert!(unexpected_rs_invalid.is_empty(), "unexpected Rust-invalid / JS-valid styles: {unexpected_rs_invalid:?}",);
    assert!(
        missing_layers.is_empty(),
        "oracle layers missing from compiled Rust styles ({}):\n{}",
        missing_layers.len(),
        missing_layers.iter().take(10).cloned().collect::<Vec<_>>().join("\n"),
    );
    assert!(
        entries_checked >= min_styles,
        "only {entries_checked} differential entries checked across {} styles (expected at least {min_styles})",
        js_rows.len(),
    );
    assert!(
        eval_mismatches.is_empty(),
        "JS vs Rust evaluation mismatches ({}):\n{}",
        eval_mismatches.len(),
        eval_mismatches.iter().take(10).cloned().collect::<Vec<_>>().join("\n"),
    );
    assert!(
        raw_mismatches.is_empty(),
        "JS vs Rust raw result mismatches before default substitution ({}):\n{}",
        raw_mismatches.len(),
        raw_mismatches.iter().take(10).cloned().collect::<Vec<_>>().join("\n"),
    );
    assert!(unsupported.is_empty(), "properties the oracle evaluated but ml-style-vm does not know: {unsupported:?}");
    assert!(
        archive_mismatches.is_empty(),
        "live vs archive-restored evaluation mismatches ({}):\n{}",
        archive_mismatches.len(),
        archive_mismatches.iter().take(10).cloned().collect::<Vec<_>>().join("\n"),
    );
}
