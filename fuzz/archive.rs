#![no_main]
//! Fuzz `Archive::from_bytes`, `Archive::restore`, `Expression::from_archive`,
//! `Style::from_archive`, and evaluation of restored objects on both raw bytes
//! and header/CRC32-repaired bytes so mutations reach the inner decoder.

use ml_style_vm::{
    CanonicalTileId, Environment, EvalContext, Expression, Feature, GeometryType, Properties, Value,
    analysis::PropertyKeys,
    archive::{ARCHIVE_VERSION, Archive, ArchiveBuilder, format_key},
    compile_expression, compile_filter,
    plan::FilterPlan,
    style::Style,
};
use serde_json::json;
use std::path::Path;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

const SLOW: Duration = Duration::from_secs(1);
const ZOOMS: [f64; 3] = [0.0, 8.0, 14.5];
const TAG_COUNT: u8 = 11;

const TILE: CanonicalTileId = CanonicalTileId { z: 3, x: 4, y: 2 };
fn features() -> &'static [(Feature, Shape)] {
    static FEATURES: OnceLock<Vec<(Feature, Shape)>> = OnceLock::new();
    FEATURES.get_or_init(|| {
        let Value::Object(props) =
            Value::from_json(&json!({"x": 2, "y": -0.0, "class": "road", "name": "ab", "b": true, "n": null}))
        else {
            unreachable!()
        };
        let shapes: [(GeometryType, Vec<Vec<[f64; 2]>>); 3] = [
            (GeometryType::Point, vec![vec![[4096.0, 4096.0]]]),
            (GeometryType::LineString, vec![vec![[0.0, 0.0], [8192.0, 8192.0]]]),
            (GeometryType::Polygon, vec![vec![[0.0, 0.0], [8192.0, 0.0], [8192.0, 8192.0], [0.0, 0.0]]]),
        ];
        let mut out: Vec<(Feature, Shape)> = shapes
            .into_iter()
            .map(|(ty, geometry)| {
                let mut f = Feature::new(Properties::Object(props.clone()));
                f.geometry_type = Some(ty);
                {
                    let shape = Shape::new(&f, TILE, geometry);
                    (f, shape)
                }
            })
            .collect();
        let empty = Feature::default();
        out.push((empty.clone(), Shape::new(&empty, TILE, Vec::new())));
        out
    })
}

fn write_seeds(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let num_spec = json!({"type": "number", "default": 0});
    let str_spec = json!({"type": "string", "default": ""});
    let color_spec = json!({"type": "color", "default": "#000000"});
    let bool_spec = json!({"type": "boolean", "default": false});

    let exprs: [(&str, Expression); 5] = [
        (
            "expr-arith",
            compile_expression(
                &json!([
                    "let",
                    "n",
                    ["coalesce", ["get", "x"], 1],
                    ["+", ["var", "n"], ["interpolate", ["linear"], ["zoom"], 0, 1, 14, 8]]
                ]),
                &num_spec,
                None,
            )
            .expect("arith seed"),
        ),
        (
            "expr-match",
            compile_expression(
                &json!(["match", ["get", "class"], ["road", "path"], ["case", ["has", "b"], 2, 1], 0]),
                &num_spec,
                None,
            )
            .expect("match seed"),
        ),
        (
            "expr-string",
            compile_expression(
                &json!(["join", ["split", ["concat", ["coalesce", ["get", "name"], ""], "東京"], "a"], "-"]),
                &str_spec,
                None,
            )
            .expect("string seed"),
        ),
        (
            "expr-color",
            compile_expression(
                &json!(["interpolate-hcl", ["linear"], ["zoom"], 0, "rgba(10, 20, 30, 0.5)", 12, "#ff8800"]),
                &color_spec,
                None,
            )
            .expect("color seed"),
        ),
        (
            "expr-spatial",
            compile_expression(
                &json!([
                    "all",
                    ["==", ["geometry-type"], "LineString"],
                    ["in", ["get", "class"], ["literal", ["road", "rail"]]]
                ]),
                &bool_spec,
                None,
            )
            .expect("spatial seed"),
        ),
    ];

    for (name, expr) in &exprs {
        let bytes = expr.to_archive().expect("expr archive").to_bytes().expect("expr bytes");
        std::fs::write(dir.join(name), bytes).expect("write expr seed");
    }

    let filters: Vec<Arc<Expression>> = [
        json!(["all", [">=", ["get", "x"], 0], ["<", ["zoom"], 16]]),
        json!(["any", ["==", ["get", "class"], "road"], ["!", ["has", "n"]]]),
        json!(["in", "class", "road", "path"]),
    ]
    .into_iter()
    .map(|f| Arc::new(compile_filter(&f, None).expect("filter seed")))
    .collect();
    let plan = FilterPlan::new(&filters);

    let style = Style::parse(json!({
        "version": 8,
        "sources": {"v": {"type": "vector", "url": "local://tiles"}},
        "layers": [
            {
                "id": "roads",
                "type": "line",
                "source": "v",
                "source-layer": "roads",
                "filter": ["all", ["==", ["get", "class"], "road"], [">=", ["get", "x"], 1]],
                "layout": {"line-join": ["match", ["get", "name"], "ab", "bevel", "round"]},
                "paint": {
                    "line-width": ["interpolate", ["linear"], ["zoom"], 4, 1, 14, 6],
                    "line-color": ["step", ["zoom"], "#112233", 10, "#445566"]
                }
            },
            {
                "id": "land",
                "type": "fill",
                "source": "v",
                "source-layer": "land",
                "filter": ["has", "b"],
                "paint": {"fill-color": ["case", ["==", ["get", "b"], true], "#aabbcc", "#000000"]}
            }
        ]
    }))
    .expect("style seed");

    let style_bytes = style.to_archive().expect("style archive").to_bytes().expect("style bytes");
    std::fs::write(dir.join("style"), style_bytes).expect("write style seed");

    let mut plan_builder = ArchiveBuilder::default();
    plan_builder.filter_plan(&plan).expect("add filter plan");
    plan_builder.property_keys(&PropertyKeys::for_layers(style.layers())).expect("add property keys");
    let plan_bytes = plan_builder.finish().to_bytes().expect("plan bytes");
    std::fs::write(dir.join("filter-plan"), plan_bytes).expect("write plan seed");

    let mut bundle = ArchiveBuilder::default();
    bundle.document(&style).expect("bundle doc");
    bundle.filter_plan(&plan).expect("bundle plan");
    bundle.property_keys(&PropertyKeys::for_layers(style.layers())).expect("bundle keys");
    bundle.expression(&Arc::new(exprs[0].1.clone())).expect("bundle expr");
    let bundle_bytes = bundle.finish().to_bytes().expect("bundle bytes");
    std::fs::write(dir.join("bundle"), bundle_bytes).expect("write bundle seed");
}

/// # Safety
/// libFuzzer calls this hook once before reading corpus and seed directories.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LLVMFuzzerInitialize(
    _argc: *mut core::ffi::c_int,
    _argv: *mut *mut *mut core::ffi::c_char,
) -> core::ffi::c_int {
    if let Ok(dir) = std::env::var("ARCHIVE_SEED_DIR") {
        write_seeds(Path::new(&dir));
    }
    0
}

#[used]
static KEEP_LLVM_FUZZER_INITIALIZE: unsafe extern "C" fn(
    *mut core::ffi::c_int,
    *mut *mut *mut core::ffi::c_char,
) -> core::ffi::c_int = LLVMFuzzerInitialize;

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let result = f();
    assert!(start.elapsed() < SLOW, "{what} took {:?}", start.elapsed());
    result
}

fn put_leb128(out: &mut Vec<u8>, mut n: u64) {
    while n >= 128 {
        out.push((n as u8) | 128);
        n >>= 7;
    }
    out.push(n as u8);
}

fn get_leb128(bytes: &mut &[u8], bits: u32) -> Option<u64> {
    let mut n = 0u64;
    for shift in (0..bits).step_by(7) {
        let (&b, rest) = bytes.split_first()?;
        *bytes = rest;
        if (shift == 63 && b > 1) || (shift > 0 && b == 0) {
            return None;
        }
        n |= u64::from(b & 127) << shift;
        if b < 128 {
            return Some(n);
        }
    }
    None
}

fn header_prefix() -> &'static [u8] {
    static HEADER: OnceLock<Vec<u8>> = OnceLock::new();
    HEADER.get_or_init(|| {
        let key = format_key();
        let (_, rest) = key.split_once('-').expect("format_key version separator");
        let (schema_hex, release) = rest.split_once('-').expect("format_key schema separator");
        let schema = u64::from_str_radix(schema_hex, 16).expect("format_key hex schema");
        let mut out = Vec::with_capacity(32 + release.len());
        out.extend_from_slice(b"MSEA");
        put_leb128(&mut out, u64::from(ARCHIVE_VERSION));
        put_leb128(&mut out, schema);
        put_leb128(&mut out, release.len() as u64);
        out.extend_from_slice(release.as_bytes());
        out
    })
}

struct Crc32(u32);

impl Crc32 {
    fn new() -> Self {
        Self(0xFFFF_FFFF)
    }

    fn update(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            let mut c = (self.0 ^ u32::from(byte)) & 0xFF;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            self.0 = (self.0 >> 8) ^ c;
        }
    }

    fn finalize(self) -> u32 {
        !self.0
    }
}

fn strip_envelope_prefix<'a>(bytes: &'a [u8], header: &[u8]) -> &'a [u8] {
    if let Some(mut rest) = bytes.strip_prefix(header)
        && get_leb128(&mut rest, 32).is_some()
    {
        return rest;
    }
    if let Some(mut rest) = bytes.strip_prefix(b"MSEA") {
        let ok = get_leb128(&mut rest, 16).is_some()
            && get_leb128(&mut rest, 64).is_some()
            && get_leb128(&mut rest, 32).and_then(|n| rest.get(n as usize..)).map(|r| rest = r).is_some()
            && get_leb128(&mut rest, 32).is_some();
        if ok {
            return rest;
        }
    }
    bytes
}

/// Rebuild the archive header, align record lengths to the available payload,
/// and recompute the IEEE CRC32 checksum so fuzzer inputs pass the outer
/// integrity check and exercise the inner record decoder and verifier.
fn repair_archive(bytes: &[u8], header: &[u8]) -> Option<Vec<u8>> {
    let mut cur = strip_envelope_prefix(bytes, header);
    let string_count = usize::try_from(get_leb128(&mut cur, 32)?).ok()?;
    if string_count > cur.len() {
        return None;
    }
    let mut strings = Vec::with_capacity(string_count.min(1024));
    for _ in 0..string_count {
        let len = usize::try_from(get_leb128(&mut cur, 32)?).ok()?;
        let (raw, rest) = cur.split_at_checked(len)?;
        let s = std::str::from_utf8(raw).ok()?;
        cur = rest;
        strings.push(s);
    }
    let record_count = usize::try_from(get_leb128(&mut cur, 32)?).ok()?;
    if record_count > cur.len() {
        return None;
    }
    let mut records = Vec::with_capacity(record_count.min(1024));
    for _ in 0..record_count {
        let (&tag, rest) = cur.split_first()?;
        cur = rest;
        let len = u32::try_from(get_leb128(&mut cur, 32)?).ok()?;
        records.push((tag % TAG_COUNT, len));
    }
    let payload = cur;
    if let Some(((_, last_len), head)) = records.split_last_mut() {
        let mut used = 0usize;
        for (_, len) in head {
            let clamped = (*len as usize).min(payload.len().saturating_sub(used));
            *len = clamped as u32;
            used += clamped;
        }
        *last_len = (payload.len() - used) as u32;
    } else if !payload.is_empty() {
        return None;
    }

    let mut crc = Crc32::new();
    crc.update(&(strings.len() as u64).to_le_bytes());
    for s in &strings {
        crc.update(&(s.len() as u64).to_le_bytes());
        crc.update(s.as_bytes());
    }
    crc.update(&(records.len() as u64).to_le_bytes());
    for &(tag, len) in &records {
        crc.update(&[tag]);
        crc.update(&len.to_le_bytes());
    }
    crc.update(payload);
    let checksum = crc.finalize();

    let mut out = Vec::with_capacity(header.len() + bytes.len() + 16);
    out.extend_from_slice(header);
    put_leb128(&mut out, u64::from(checksum));
    put_leb128(&mut out, strings.len() as u64);
    for s in &strings {
        put_leb128(&mut out, s.len() as u64);
        out.extend_from_slice(s.as_bytes());
    }
    put_leb128(&mut out, records.len() as u64);
    for &(tag, len) in &records {
        out.push(tag);
        put_leb128(&mut out, u64::from(len));
    }
    out.extend_from_slice(payload);
    Some(out)
}

fn eval_expression(expr: &Expression, features: &[(Feature, Shape)]) {
    let mut scan = expr.scan();
    for (feature, shape) in features {
        for &z in &ZOOMS {
            let ctx = EvalContext::at_zoom(z).with_feature(feature);
            timed("evaluating restored expression", || {
                let _ = expr.evaluate_spatial(&ctx, &shape.row());
                let _ = expr.try_evaluate_spatial(&ctx, &shape.row());
                let _ = scan.evaluate_spatial(&ctx, &shape.row());
            });
        }
    }
}

fn eval_style(doc: &Style, features: &[(Feature, Shape)]) {
    for layer in doc.layers().iter().take(16) {
        if let Some(filter) = layer.filter() {
            eval_expression(filter, features);
        }
        for (feature, shape) in features {
            let ctx = EvalContext::at_zoom(8.0).with_feature(feature);
            timed("evaluating restored layer properties", || {
                let _ = layer.is_hidden(&ctx);
                for prop in layer.paint_properties().values().take(16) {
                    let _ = prop.evaluate_spatial(&ctx, &shape.row());
                }
                for prop in layer.layout_properties().values().take(16) {
                    let _ = prop.evaluate_spatial(&ctx, &shape.row());
                }
            });
        }
    }
}

fn exercise(bytes: &[u8], features: &[(Feature, Shape)]) {
    let Ok(archive) = timed("decoding archive bytes", || Archive::from_bytes(bytes)) else {
        return;
    };
    let Ok(restored) = timed("restoring archive", || archive.restore()) else {
        return;
    };

    if restored.document.is_some() {
        let doc = timed("Style::from_archive", || {
            Style::from_archive(Archive::from_bytes(bytes).expect("re-decode valid bytes"))
                .expect("document already restored")
        });
        eval_style(&doc, features);
    } else if restored.expressions.len() == 1 {
        let expr = timed("Expression::from_archive", || {
            Expression::from_archive(Archive::from_bytes(bytes).expect("re-decode valid bytes"))
                .expect("expression already restored")
        });
        eval_expression(&expr, features);
    }

    for expr in restored.expressions.iter().take(16) {
        eval_expression(expr, features);
    }

    let empty = ml_style_vm::Object::default();
    for plan in restored.filter_plans.iter().take(8) {
        let mut mask = vec![false; plan.filter_count()];
        for &z in &ZOOMS {
            let mut scan = plan.scan(&Environment::at_zoom(z));
            for (feature, shape) in features {
                let ctx = EvalContext::at_zoom(z).with_feature_and_state(feature, &empty);
                timed("evaluating restored filter plan", || {
                    plan.evaluate_spatial(&ctx, &shape.row(), &mut mask).unwrap();
                    scan.evaluate_spatial(feature, Some(&empty), &shape.row(), &mut mask).unwrap();
                });
            }
        }
    }
}

/// # Safety
/// libFuzzer supplies a readable buffer of `size` bytes for this call.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn LLVMFuzzerTestOneInput(data: *const u8, size: usize) -> i32 {
    if size == 0 {
        return -1;
    }
    let bytes = unsafe { std::slice::from_raw_parts(data, size) };
    let features = features();

    // 1. Raw arbitrary bytes (exercises magic/version/schema/varint/checksum rejection).
    exercise(bytes, features);

    // 2. Header- and CRC32-repaired bytes (reaches the inner record decoder and bytecode verifier).
    if let Some(repaired) = repair_archive(bytes, header_prefix()) {
        exercise(&repaired, features);
    }
    0
}

#[path = "../tests/support/spatial.rs"]
mod spatial;
use spatial::Shape;
