#![no_main]
//! Fuzz `Archive::from_bytes`, `Archive::restore`, `Expression::from_archive`,
//! `Style::from_archive`, and evaluation of restored objects on both raw bytes
//! and header/CRC32-repaired bytes so mutations reach the inner decoder.

use ml_style_vm::{
    CanonicalTileId, Environment, EvalContext, Expression, Feature, GeometryType, Properties, Value,
    archive::{ARCHIVE_VERSION, Archive, format_key},
    style::Style,
};
use serde_json::json;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const SLOW: Duration = Duration::from_secs(1);
const ZOOMS: [f64; 3] = [0.0, 8.0, 14.5];
const TAG_COUNT: u8 = 11;

fn features() -> Vec<Feature> {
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
    let mut out: Vec<Feature> = shapes
        .into_iter()
        .map(|(ty, geometry)| {
            let mut f = Feature::new(Properties::Object(props.clone()));
            f.geometry_type = Some(ty);
            f.with_geometry(geometry)
        })
        .collect();
    out.push(Feature::default());
    out
}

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

fn eval_expression(expr: &Expression, features: &[Feature], canonical: Option<CanonicalTileId>) {
    let mut scan = expr.scan();
    for feature in features {
        for &z in &ZOOMS {
            let mut ctx = EvalContext::at_zoom(z).with_feature(feature);
            ctx.canonical = canonical;
            timed("evaluating restored expression", || {
                let _ = expr.evaluate(&ctx);
                let _ = expr.try_evaluate(&ctx);
                let _ = scan.evaluate(&ctx);
            });
        }
    }
}

fn eval_style(doc: &Style, features: &[Feature], canonical: Option<CanonicalTileId>) {
    for layer in doc.layers().iter().take(16) {
        if let Some(filter) = layer.filter() {
            eval_expression(filter, features, canonical);
        }
        for feature in features {
            let mut ctx = EvalContext::at_zoom(8.0).with_feature(feature);
            ctx.canonical = canonical;
            timed("evaluating restored layer properties", || {
                let _ = layer.is_hidden(&ctx);
                let _ = layer.paint("line-width").evaluate(&ctx);
                let _ = layer.paint("fill-color").evaluate(&ctx);
            });
        }
    }
}

fn exercise(bytes: &[u8], features: &[Feature], canonical: Option<CanonicalTileId>) {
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
        eval_style(&doc, features, canonical);
    } else if restored.expressions.len() == 1 {
        let expr = timed("Expression::from_archive", || {
            Expression::from_archive(Archive::from_bytes(bytes).expect("re-decode valid bytes"))
                .expect("expression already restored")
        });
        eval_expression(&expr, features, canonical);
    }

    for expr in restored.expressions.iter().take(16) {
        eval_expression(expr, features, canonical);
    }

    for plan in restored.filter_plans.iter().take(8) {
        let mut mask = vec![false; plan.filter_count()];
        for &z in &ZOOMS {
            let mut scan = plan.scan(&Environment::at_zoom(z));
            for feature in features {
                let mut ctx = EvalContext::at_zoom(z).with_feature(feature);
                ctx.canonical = canonical;
                timed("evaluating restored filter plan", || {
                    plan.evaluate(&ctx, &mut mask);
                    scan.evaluate(feature, &mut mask);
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
    let canonical = Some(CanonicalTileId { z: 3, x: 4, y: 2 });

    // 1. Raw arbitrary bytes (exercises magic/version/schema/varint/checksum rejection).
    exercise(bytes, &features, canonical);

    // 2. Header- and CRC32-repaired bytes (reaches the inner record decoder and bytecode verifier).
    if let Some(repaired) = repair_archive(bytes, header_prefix()) {
        exercise(&repaired, &features, canonical);
    }
    0
}
