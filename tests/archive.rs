#![cfg(feature = "archive")]
use ml_style_vm::{
    EvalContext, Feature, Properties, Value,
    analysis::PropertyKeys,
    archive::{Archive, ArchiveBuilder, ArchiveError},
    plan::FilterPlan,
    style::Style,
};
use serde_json::json;
use std::sync::Arc;
fn style() -> Style {
    Style::parse_lenient(
        json!({"version":8,"sources":{"v":{"type":"vector","tiles":["https://example.org/{z}/{x}/{y}"]},"g":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}},"light":{"intensity":0.4},"sprite":"images","glyphs":"glyphs","state":{"n":{"default":1}},
 "layers":[{"id":"a","type":"line","source":"v","source-layer":"x","filter":["==",["get","class"],"road"],"paint":{"line-width":["interpolate",["linear"],["zoom"],0,["number",["get","w"]],10,12]}},
 {"id":"b","type":"line","source":"v","source-layer":"x","filter":["==",["get","class"],"trail"],"paint":{"line-width":{"stops":[[1,1],[10,10]]}}}]}),
    )
}

fn snapshot() -> Archive {
    let doc = style();
    let filters: Vec<_> = doc.layers().iter().map(|l| l.filter().unwrap().clone()).collect();
    let mut b = ArchiveBuilder::default();
    b.style(&doc).unwrap();
    assert_eq!(b.style(&doc), Err(ArchiveError::Duplicate));
    assert_eq!(b.expression(&filters[0]).unwrap(), 0);
    let distinct = Arc::new((*filters[0]).clone());
    assert_ne!(b.expression(&distinct).unwrap(), 0);
    b.filter_plan(&FilterPlan::new(&filters)).unwrap();
    b.finish()
}

fn round_trip(archive: Archive) -> Archive {
    Archive::from_bytes(&archive.to_bytes().unwrap()).unwrap()
}

#[test]
fn shared_plans() {
    fn shared<T: Send + Sync>() {}
    shared::<Archive>();
    shared::<ArchiveBuilder>();
    shared::<ml_style_vm::archive::Restored>();
    let out = round_trip(snapshot()).restore().unwrap();
    let doc = out.style.unwrap();
    let e = doc.layers()[0].filter().unwrap();
    assert!(Arc::ptr_eq(e, &out.expressions[0]));
    assert!(!Arc::ptr_eq(e, out.expressions.last().unwrap()));
    let Value::Object(props) = Value::from_json(&json!({"class":"road","w":2})) else { unreachable!() };
    let props = Properties::Object(props);
    let f = Feature::new(props);
    let ctx = EvalContext::at_zoom(5.).with_feature(&f);
    let mut mask = [false; 2];
    out.filter_plans[0].evaluate(&ctx, &mut mask).unwrap();
    assert_eq!(mask, [true, false]);
}

#[test]
fn property_analyses_keep_registration_order_and_distinguish_empty_from_all() {
    let doc = style();
    let keys = PropertyKeys::for_layers(doc.layers());
    assert_eq!(keys, PropertyKeys::Known(["class".into(), "w".into()].into()));
    let empty = PropertyKeys::Known(Default::default());
    let extra = PropertyKeys::Known(["a".into(), "class".into(), "地名".into()].into());
    let mut b = ArchiveBuilder::default();
    b.style(&doc).unwrap();
    let expected = [keys.clone(), PropertyKeys::All, empty, extra, keys];
    for (i, k) in expected.iter().enumerate() {
        assert_eq!(b.property_keys(k).unwrap() as usize, i);
    }
    let out = round_trip(b.finish()).restore().unwrap();
    assert_eq!(out.property_keys, expected);
    assert_eq!(PropertyKeys::for_layers(out.style.unwrap().layers()), out.property_keys[0]);
}

#[test]
fn feature_state_keys_survive_archive_round_trip() {
    let doc = Style::parse_lenient(json!({"version":8,"layers":[
        {"id":"hover","type":"line","paint":{
            "line-width":["case",["boolean",["feature-state","hover"],false],4,1],
            "line-color":["coalesce",["feature-state","color"],"#000"]
        }},
        {"id":"dynamic","type":"line","paint":{
            "line-opacity":["number",["feature-state",["string",["get","k"]]],1]
        }},
        {"id":"plain","type":"line","paint":{"line-width":2}}
    ]}));
    let expr = Arc::new(
        ml_style_vm::compile_expression(
            &json!(["coalesce", ["feature-state", "selected"], ["feature-state", "hover"]]),
            &json!({"type":"boolean"}),
            None,
        )
        .unwrap(),
    );
    let mut b = ArchiveBuilder::default();
    b.style(&doc).unwrap();
    let expr_id = b.expression(&expr).unwrap() as usize;
    b.property_keys(&doc.layers()[0].feature_state_keys()).unwrap();
    let out = round_trip(b.finish()).restore().unwrap();
    let restored = out.style.unwrap();
    for (orig, copy) in doc.layers().iter().zip(restored.layers()) {
        assert_eq!(copy.feature_state_keys(), orig.feature_state_keys());
    }
    assert_eq!(restored.layers()[0].feature_state_keys(), out.property_keys[0]);
    assert_eq!(
        restored.layers()[0].paint("line-width").feature_state_keys(),
        PropertyKeys::Known(["hover".into()].into())
    );
    assert_eq!(restored.layers()[1].feature_state_keys(), PropertyKeys::All);
    assert_eq!(restored.layers()[2].feature_state_keys(), PropertyKeys::Known(Default::default()));
    assert_eq!(out.expressions[expr_id].feature_state_keys(), expr.feature_state_keys());
}

#[test]
fn binary_envelope_checks_lengths_version_and_checksum() {
    let bytes = snapshot().to_bytes().unwrap();
    assert_eq!(bytes, snapshot().to_bytes().unwrap());
    for end in 0..bytes.len() {
        assert!(Archive::from_bytes(&bytes[..end]).is_err());
    }
    let mut bad = bytes.clone();
    bad[4] = 0;
    assert!(matches!(Archive::from_bytes(&bad), Err(ArchiveError::Version)));
    let mut bad = bytes.clone();
    bad.push(0);
    assert!(Archive::from_bytes(&bad).is_err());
    let mut bad = bytes;
    *bad.last_mut().unwrap() ^= 1;
    assert!(matches!(Archive::from_bytes(&bad).unwrap().restore(), Err(ArchiveError::Corrupt)));
}

#[test]
fn string_match_rebuilds_its_index_after_restore() {
    let labels: Vec<_> = (0..96).map(|i| format!("key-{i}")).collect();
    let input = json!(["match", ["get", "class"], labels, 1, "other", 2, 3]);
    let expr = Arc::new(ml_style_vm::compile_expression(&input, &json!({"type":"number"}), None).unwrap());
    let mut builder = ArchiveBuilder::default();
    let id = builder.expression(&expr).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap();
    for (class, expected) in [("key-95", 1.), ("other", 2.), ("missing", 3.)] {
        let Value::Object(props) = Value::from_json(&json!({"class":class})) else { unreachable!() };
        let f = Feature::new(Properties::Object(props));
        assert_eq!(restored.expressions[id as usize].evaluate(&EvalContext::new(&f)).as_f64(), Some(expected));
    }
}

#[test]
fn filter_plan_archive_is_independent_of_cached_zooms() {
    let expr = ml_style_vm::compile_filter(&json!(["step", ["zoom"], false, 10, true]), None).unwrap();
    let plan = FilterPlan::new(&[Arc::new(expr)]);
    let save = || {
        let mut builder = ArchiveBuilder::default();
        builder.filter_plan(&plan).unwrap();
        builder.finish().to_bytes().unwrap()
    };
    let cold = save();
    let feature = Feature::default();
    let mut out = [false];
    plan.scan(&ml_style_vm::Environment::at_zoom(11.)).evaluate(&feature, &mut out).unwrap();
    assert_eq!(out, [true]);
    assert_eq!(save(), cold);
    let restored = Archive::from_bytes(&cold).unwrap().restore().unwrap();
    for z in [5., 10., 9., 12.] {
        let mut scan = restored.filter_plans[0].scan(&ml_style_vm::Environment::at_zoom(z));
        scan.evaluate(&feature, &mut out).unwrap();
        assert_eq!(out, [z >= 10.]);
        assert!(scan.zoom_range().contains(&z));
    }
}

#[test]
fn index_of_preserves_offsets_and_errors_after_restore() {
    let mut items: Vec<_> = (0..24).map(|i| i.to_string()).collect();
    items[18] = items[0].clone();
    let input = json!(["index-of", "0", ["literal", items], ["number", ["get", "offset"]]]);
    let original = ml_style_vm::compile_expression(&input, &json!({"type":"number"}), None).unwrap();
    let restored = ml_style_vm::Expression::from_archive(round_trip(original.to_archive().unwrap())).unwrap();
    for (offset, expected) in [(0, 0.), (1, 18.), (-6, 18.), (19, -1.)] {
        let Value::Object(props) = Value::from_json(&json!({"offset":offset})) else { unreachable!() };
        let feature = Feature::new(Properties::Object(props));
        let ctx = EvalContext::new(&feature);
        for expr in [&original, &restored] {
            assert_eq!(expr.try_evaluate(&ctx).unwrap().as_f64(), Some(expected), "offset {offset}");
        }
    }
    let ctx = EvalContext::default();
    assert_eq!(original.try_evaluate(&ctx).unwrap_err(), restored.try_evaluate(&ctx).unwrap_err());
}

#[test]
fn string_ordering_filter_plan_round_trips_through_archive() {
    let inputs = [
        json!(["all", ["in", "ftCode", 8201], [">=", "rtCode", "4021700000"], ["<", "rtCode", "4021800000"]]),
        json!(["<", "\u{1F600}", ["string", ["get", "rtCode"]]]),
    ];
    let filters: Vec<_> = inputs.iter().map(|j| Arc::new(ml_style_vm::compile_filter(j, None).unwrap())).collect();
    let plan = FilterPlan::new(&filters);
    let mut builder = ArchiveBuilder::default();
    builder.filter_plan(&plan).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap();
    let restored_plan = &restored.filter_plans[0];
    for props in [
        json!({"ftCode": 8201, "rtCode": "4021750000"}),
        json!({"ftCode": 8201, "rtCode": "4021800000"}),
        json!({"ftCode": 8201, "rtCode": "\u{E000}"}),
        json!({"ftCode": 8201, "rtCode": 4021750000u64}),
    ] {
        let Value::Object(obj) = Value::from_json(&props) else { unreachable!() };
        let f = Feature::new(Properties::Object(obj));
        let ctx = EvalContext::new(&f);
        let (mut expected, mut actual) = ([false; 2], [false; 2]);
        plan.evaluate(&ctx, &mut expected).unwrap();
        restored_plan.evaluate(&ctx, &mut actual).unwrap();
        assert_eq!(actual, expected, "{props}");
    }
}

#[test]
fn sparse_override_survives_archive_restore() {
    let doc = Style::parse_lenient(json!({
        "version": 8,
        "sources": {"v": {"type": "vector", "url": "tiles.json", "sparse": false}},
        "layers": []
    }));
    let mut builder = ArchiveBuilder::default();
    builder.style(&doc).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap().style.unwrap();
    let ml_style_vm::source::Source::Vector(source) = &restored.sources()[0].1 else {
        panic!("expected vector source")
    };
    assert!(!source.tile_json(Some(&json!({"sparse": true}))).sparse);
}

#[test]
fn attribution_survives_archive_restore() {
    use ml_style_vm::source::Source;
    let doc = Style::parse_lenient(json!({
        "version":8, "layers":[], "sources":{
            "tiles":{"type":"vector","url":"tiles.json","attribution":""},
            "points":{"type":"geojson","data":"points.json","attribution":"<b>©</b>"}
        }
    }));
    let mut builder = ArchiveBuilder::default();
    builder.style(&doc).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap().style.unwrap();
    let source = |name: &str| &restored.sources().iter().find(|(id, _)| id == name).unwrap().1;
    let Source::Vector(tiles) = source("tiles") else { panic!() };
    assert_eq!(tiles.tile_json(Some(&json!({"attribution":"fallback"}))).attribution.as_deref(), Some(""));
    let Source::GeoJson(points) = source("points") else { panic!() };
    assert_eq!(points.options.attribution.as_deref(), Some("<b>©</b>"));
}

#[test]
fn root_metadata_survives_archive_restore() {
    let doc = Style::parse(json!({
        "version": 8,
        "name": "Archived",
        "metadata": {"k": [1, "v"]},
        "center": [139.7, 35.6],
        "centerAltitude": 50,
        "zoom": 11.5,
        "bearing": 10,
        "pitch": 30,
        "roll": 0,
        "transition": {"duration": 250, "delay": 50},
        "font-faces": {
            "Body": "https://example.org/body.woff2",
            "JP": [{"url": "https://example.org/jp.woff2", "unicode-range": ["U+3000-30FF"]}]
        },
        "sources": {},
        "layers": []
    }))
    .unwrap();
    let restored = Style::from_archive(round_trip(doc.to_archive().unwrap())).unwrap();
    assert_eq!(restored.name(), Some("Archived"));
    assert_eq!(restored.metadata(), Some(&json!({"k": [1, "v"]})));
    assert_eq!(restored.center(), Some([139.7, 35.6]));
    assert_eq!(restored.center_altitude(), Some(50.0));
    assert_eq!(restored.zoom(), Some(11.5));
    assert_eq!(restored.bearing(), Some(10.0));
    assert_eq!(restored.pitch(), Some(30.0));
    assert_eq!(restored.roll(), Some(0.0));
    assert_eq!(restored.transition(), doc.transition());
    assert_eq!(restored.font_faces(), doc.font_faces());
}

#[test]
fn paint_transitions_survive_archive_restore() {
    use ml_style_vm::style::Paint;
    let doc = Style::parse(json!({
        "version": 8,
        "transition": {"duration": 500, "delay": 25},
        "sources": {},
        "layers": [{
            "id": "sky",
            "type": "background",
            "paint": {
                "background-color": "#112233",
                "background-color-transition": {"duration": 200},
                "background-opacity-transition": {"delay": 0}
            }
        }]
    }))
    .unwrap();
    let restored = Style::from_archive(round_trip(doc.to_archive().unwrap())).unwrap();
    let layer = &restored.layers()[0];
    let color = layer.paint_transition(Paint::BackgroundColor).unwrap();
    assert_eq!((color.duration, color.delay), (Some(200.0), None));
    let resolved = color.resolve(restored.transition());
    assert_eq!((resolved.duration, resolved.delay), (200.0, 25.0));
    let opacity = layer.paint_transition(Paint::BackgroundOpacity).unwrap();
    assert_eq!((opacity.duration, opacity.delay), (None, Some(0.0)));
    assert_eq!(layer.paint_transitions().len(), 2);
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

fn ieee_crc32(chunks: &[&[u8]]) -> u32 {
    let mut state = 0xFFFF_FFFFu32;
    for chunk in chunks {
        for &byte in *chunk {
            let mut c = (state ^ u32::from(byte)) & 0xFF;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            state = (state >> 8) ^ c;
        }
    }
    !state
}

fn repair_archive_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    let key = ml_style_vm::archive::format_key();
    let (_, rest) = key.split_once('-')?;
    let (schema_hex, release) = rest.split_once('-')?;
    let schema = u64::from_str_radix(schema_hex, 16).ok()?;
    let mut header = Vec::new();
    header.extend_from_slice(b"MSEA");
    put_leb128(&mut header, u64::from(ml_style_vm::archive::ARCHIVE_VERSION));
    put_leb128(&mut header, schema);
    put_leb128(&mut header, release.len() as u64);
    header.extend_from_slice(release.as_bytes());

    let mut cur = bytes.strip_prefix(header.as_slice()).unwrap_or(bytes);
    if bytes.starts_with(&header) {
        let _old_checksum = get_leb128(&mut cur, 32)?;
    }
    let string_count = usize::try_from(get_leb128(&mut cur, 32)?).ok()?;
    if string_count > cur.len() {
        return None;
    }
    let mut strings = Vec::with_capacity(string_count.min(1024));
    for _ in 0..string_count {
        let len = usize::try_from(get_leb128(&mut cur, 32)?).ok()?;
        let (raw, rest) = cur.split_at_checked(len)?;
        strings.push(std::str::from_utf8(raw).ok()?);
        cur = rest;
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
        records.push((tag % 11, len));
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

    let mut hash_buf = Vec::new();
    hash_buf.extend_from_slice(&(strings.len() as u64).to_le_bytes());
    for s in &strings {
        hash_buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        hash_buf.extend_from_slice(s.as_bytes());
    }
    hash_buf.extend_from_slice(&(records.len() as u64).to_le_bytes());
    for &(tag, len) in &records {
        hash_buf.push(tag);
        hash_buf.extend_from_slice(&len.to_le_bytes());
    }
    let checksum = ieee_crc32(&[&hash_buf, payload]);

    let mut out = header;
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

#[test]
fn crc32_repaired_archive_mutations_do_not_panic() {
    let expr = ml_style_vm::compile_expression(
        &json!(["match", ["get", "class"], ["road", "path"], ["+", ["zoom"], 1], 0]),
        &json!({"type": "number"}),
        None,
    )
    .unwrap();
    let expr_bytes = expr.to_archive().unwrap().to_bytes().unwrap();
    let style_bytes = snapshot().to_bytes().unwrap();

    // Repairing a valid archive preserves exact wire bytes and restores cleanly.
    assert_eq!(repair_archive_bytes(&expr_bytes).as_deref(), Some(expr_bytes.as_slice()));
    assert_eq!(repair_archive_bytes(&style_bytes).as_deref(), Some(style_bytes.as_slice()));
    let restored_expr = ml_style_vm::Expression::from_archive(Archive::from_bytes(&expr_bytes).unwrap()).unwrap();
    let restored_style = Style::from_archive(Archive::from_bytes(&style_bytes).unwrap()).unwrap();

    let feature = Feature::default();
    let ctx = EvalContext::at_zoom(8.0).with_feature(&feature);
    let _ = restored_expr.evaluate(&ctx);
    for layer in restored_style.layers() {
        if let Some(filter) = layer.filter() {
            let _ = filter.evaluate(&ctx);
        }
    }

    for original in [&expr_bytes, &style_bytes] {
        // Flip bytes across the archive and repair CRC32 so each mutation
        // reaches the inner record decoder and bytecode verifier.
        for i in (0..original.len()).step_by(3) {
            let mut mutated = original.clone();
            mutated[i] ^= 0x5A;
            let _ = Archive::from_bytes(&mutated).and_then(Archive::restore);
            if let Some(repaired) = repair_archive_bytes(&mutated)
                && let Ok(archive) = Archive::from_bytes(&repaired)
                && let Ok(restored) = archive.restore()
            {
                // A mutated bytecode immediate can remain structurally valid while diverging
                // from the unmutated fallback AST, so only evaluate when internal-verify-vm
                // is not asserting AST-vs-tape equivalence.
                #[cfg(not(feature = "internal-verify-vm"))]
                {
                    for e in &restored.expressions {
                        let _ = e.evaluate(&ctx);
                    }
                    if let Some(doc) = &restored.style {
                        for layer in doc.layers() {
                            if let Some(filter) = layer.filter() {
                                let _ = filter.evaluate(&ctx);
                            }
                        }
                    }
                }
                #[cfg(feature = "internal-verify-vm")]
                let _ = restored;
            }
        }
    }
}

#[test]
fn text_field_label_variants_survive_archive_restore() {
    let inputs = [
        json!([
            "let",
            "parts",
            ["split", ["coalesce", ["get", "name_en"], "Unknown"], ";"],
            [
                "join",
                ["split", ["match", -1, -1, ["join", ["var", "parts"], " • "], ["at", 0, ["var", "parts"]]], "§"],
                ";"
            ]
        ]),
        json!(["let", "v", ["get", "name"], ["format",
            ["var", "v"], {"font-scale":1.0}, "\n", "",
            ["case", ["==", ["var", "v"], ["get", "name_en"]], "", ["coalesce", ["get", "name_en"], ""]],
            {"font-scale":0.8}, ["get","suffix"]
        ]]),
        json!(["coalesce", ["get", "name_en"], ["get", "name"], ""]),
        json!(["coalesce", ["get", "name_en"], ["get", "name"], "Unknown"]),
        json!(["case", ["has", "name"], ["get", "name"], ""]),
        json!(["format", ["coalesce", ["get", "name_en"], ["get", "name"]], {}]),
        json!([
            "let",
            "n",
            ["coalesce", ["get", "name_en"], ["get", "name"], ""],
            [
                "join",
                [
                    "split",
                    ["join", ["split", ["join", ["split", ["to-string", ["var", "n"]], ";"], "\n"], " - "], "\n"],
                    "/"
                ],
                "\n"
            ]
        ]),
    ];
    let exprs: Vec<_> = inputs
        .iter()
        .map(|j| Arc::new(ml_style_vm::compile_expression(j, &json!({"type": "formatted"}), None).unwrap()))
        .collect();
    let mut builder = ArchiveBuilder::default();
    for e in &exprs {
        builder.expression(e).unwrap();
    }
    let restored = round_trip(builder.finish()).restore().unwrap();
    for data in [
        json!({}),
        json!({"name": "Main St"}),
        json!({"name_en":"A;B§C"}),
        json!({"name": "A;B - C/D"}),
        json!({"name_en": null, "name": 42}),
        json!({"name":"A","name_en":"A"}),
        json!({"name":"山","name_en":"Mountain","suffix":"!"}),
        json!({"name":"山","name_en":"Mountain","suffix":"!","x":1,"y":2}),
    ] {
        let Value::Object(props) = Value::from_json(&data) else { unreachable!() };
        let f = Feature::new(Properties::Object(props));
        let ctx = EvalContext::new(&f);
        for (orig, copy) in exprs.iter().zip(&restored.expressions) {
            assert!(copy.try_evaluate(&ctx).unwrap().structural_eq(&orig.try_evaluate(&ctx).unwrap()));
            assert_eq!(copy.explain().execution, orig.explain().execution);
        }
    }
}

#[test]
fn compiled_feature_state_reads_survive_archive_restore() {
    let doc = Style::parse_lenient(json!({"version": 8,
        "sources": {"v": {"type": "vector", "tiles": ["https://example.org/{z}/{x}/{y}"]}},
        "layers": [{"id": "h", "type": "line", "source": "v", "source-layer": "x", "paint": {
            "line-width": ["case", ["boolean", ["feature-state", "hover"], false], ["*", 2, ["number", ["get", "w"], 1]], 1],
            "line-opacity": ["case", ["to-boolean", ["feature-state", "hover"]], 1.0, 0.5],
            "line-color": ["case", ["==", ["feature-state", "mode"], "on"], "red", "blue"],
            "line-gap-width": ["number", ["feature-state", ["get", "dyn"]], 0]}}]}));
    let mut builder = ArchiveBuilder::default();
    builder.style(&doc).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap().style.unwrap();
    let Value::Object(props) = Value::from_json(&json!({"w": 3, "dyn": "gap"})) else { unreachable!() };
    let f = Feature::new(Properties::Object(props));
    for name in ["line-width", "line-opacity", "line-color", "line-gap-width"] {
        let (a, b) = (doc.layers()[0].paint(name), restored.layers()[0].paint(name));
        if name != "line-gap-width" {
            assert_eq!(format!("{:?}", b.as_expression().unwrap().explain().execution), "Compiled", "{name}");
        }
        for state in [json!({}), json!({"hover": true, "mode": "on", "gap": 2}), json!({"hover": "yes", "mode": null})]
        {
            let Value::Object(st) = Value::from_json(&state) else { unreachable!() };
            let mut ctx = EvalContext::new(&f);
            ctx.set_feature_state(&*st);
            assert_eq!(b.evaluate(&ctx).to_json(), a.evaluate(&ctx).to_json(), "{name} {state}");
        }
    }
}

#[test]
fn cluster_properties_survive_archive_restore() {
    use ml_style_vm::source::Source;
    let doc = Style::parse(json!({
        "version": 8,
        "sources": {
            "pts": {
                "type": "geojson",
                "data": {"type": "FeatureCollection", "features": []},
                "cluster": true,
                "clusterProperties": {
                    "sum": ["+", ["get", "count"]],
                    "peak": [["max", ["accumulated"], ["get", "peak"]], ["number", ["get", "v"], 0]]
                }
            }
        },
        "layers": []
    }))
    .unwrap();
    let mut builder = ArchiveBuilder::default();
    builder.style(&doc).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap().style.unwrap();
    let Source::GeoJson(orig) = &doc.sources()[0].1 else { unreachable!() };
    let Source::GeoJson(copy) = &restored.sources()[0].1 else { unreachable!() };
    let orig_props = &orig.options.cluster.as_ref().unwrap().properties;
    let copy_props = &copy.options.cluster.as_ref().unwrap().properties;
    assert_eq!(copy_props.len(), orig_props.len());
    let Value::Object(props) = Value::from_json(&json!({"count": 5, "v": 7, "peak": 9})) else { unreachable!() };
    let f = Feature::new(Properties::Object(props));
    let ctx = EvalContext::new(&f).with_accumulated(Value::from(4.0));
    for (a, b) in orig_props.iter().zip(copy_props.iter()) {
        assert_eq!(b.name, a.name);
        assert_eq!(b.map.evaluate(&ctx).to_json(), a.map.evaluate(&ctx).to_json());
        assert_eq!(b.reduce.evaluate(&ctx).to_json(), a.reduce.evaluate(&ctx).to_json());
    }
}

#[test]
fn dynamic_alpha_color_ramp_survives_archive_restore() {
    let wrap = |inner: serde_json::Value, alpha: serde_json::Value| {
        json!([
            "let",
            "c",
            ["to-rgba", inner],
            ["rgba", ["at", 0, ["var", "c"]], ["at", 1, ["var", "c"]], ["at", 2, ["var", "c"]], alpha]
        ])
    };
    let expr = Arc::new(
        ml_style_vm::compile_expression(
            &json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                4,
                wrap(
                    json!(["match", ["get", "k"], "a", "rgba(200, 100, 50, 0.8)", "red"]),
                    json!(["*", ["at", 3, ["var", "c"]], 0.5])
                ),
                12,
                wrap(
                    json!(["match", ["get", "k"], "a", "rgba(50, 150, 250, 0.8)", "blue"]),
                    json!(["*", ["at", 3, ["var", "c"]], ["case", ["==", ["get", "dim"], true], 0.25, 1.0]])
                )
            ]),
            &json!({"type": "color"}),
            None,
        )
        .unwrap(),
    );
    let mut builder = ArchiveBuilder::default();
    builder.expression(&expr).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap();
    let copy = &restored.expressions[0];
    assert_eq!(copy.explain().execution, expr.explain().execution);
    for zoom in [4., 8., 12.] {
        for data in [json!({"k": "a", "dim": true}), json!({"k": "a", "dim": false}), json!({"k": "x", "dim": true})] {
            let Value::Object(props) = Value::from_json(&data) else { unreachable!() };
            let f = Feature::new(Properties::Object(props));
            let ctx = EvalContext::at_zoom(zoom).with_feature(&f);
            assert_eq!(copy.try_evaluate(&ctx).unwrap().to_json(), expr.try_evaluate(&ctx).unwrap().to_json());
        }
    }
}

#[test]
fn formatted_sections_restore_text_color_and_scale() {
    let expr = ml_style_vm::compile_expression(
        &json!(["match", ["get","code"], [1, 2],
            ["format", ["get","a"], {"text-color":"#ff8000","font-scale":0.5},
                ["coalesce",["get","b"],""], {}, ["get","c"], {"font-scale":2.0}],
            "other"]),
        &json!({"type":"formatted"}),
        None,
    )
    .unwrap();
    let restored = ml_style_vm::Expression::from_archive(round_trip(expr.to_archive().unwrap())).unwrap();
    assert_eq!(restored.explain().execution, ml_style_vm::analysis::ExecutionPath::Compiled);
    let Value::Object(props) = Value::from_json(&json!({"code":2,"a":"北","c":"駅"})) else { unreachable!() };
    let f = Feature::from_properties(props);
    let ctx = EvalContext::new(&f);
    for e in [&expr, &restored] {
        let value = e.try_evaluate(&ctx).unwrap();
        let sections = &value.as_formatted().unwrap().sections;
        assert_eq!(sections.len(), 3);
        assert_eq!(sections[0].text, "北");
        assert_eq!(sections[0].scale, Some(0.5));
        assert_eq!(sections[0].text_color.unwrap().rgba(), [1., 128. / 255., 0., 1.]);
        assert!(sections[1].text.is_empty());
        assert!(sections[1].scale.is_none() && sections[1].text_color.is_none());
        assert_eq!(sections[2].text, "駅");
        assert_eq!(sections[2].scale, Some(2.));
    }
}

#[test]
fn dynamic_image_names_survive_restore() {
    let expr = ml_style_vm::compile_expression(
        &json!([
            "match",
            ["get", "kind"],
            "a",
            ["image", ["concat", "icon-", ["get", "rank"], ["global-state", "theme"]]],
            ["image", "other"]
        ]),
        &json!({"type":"resolvedImage"}),
        None,
    )
    .unwrap();
    let mut builder = ArchiveBuilder::default();
    let id = builder.expression(&Arc::new(expr)).unwrap();
    let restored = round_trip(builder.finish()).restore().unwrap();
    let Value::Object(props) = Value::from_json(&json!({"kind":"a","rank":2})) else { panic!() };
    let feature = Feature::new(Properties::Object(props));
    let state = ml_style_vm::GlobalState::from_values(&json!({"theme":"-dark"})).unwrap();
    let ctx = EvalContext::new(&feature).with_global_state(state);
    let Value::ResolvedImage(image) = restored.expressions[id as usize].try_evaluate(&ctx).unwrap() else { panic!() };
    assert_eq!(image.name, "icon-2-dark");
}

#[test]
fn extended_label_select_name_expr_and_image_coalesce_survive_restore() {
    let label_expr = Arc::new(
        ml_style_vm::compile_expression(
            &json!([
                "case",
                ["==", ["get", "tier"], 1],
                ["format", ["get", "a"], {"font-scale": 1.0}, "\n", {}, ["get", "b"], {"font-scale": 0.75}],
                ["match", ["geometry-type"], "Point", ["coalesce", ["get", "a"], "pt"], "line"]
            ]),
            &json!({"type": "formatted"}),
            None,
        )
        .unwrap(),
    );
    let img_expr = Arc::new(
        ml_style_vm::compile_expression(
            &json!([
                "coalesce",
                [
                    "case",
                    ["==", ["to-string", ["match", ["get", "k"], "empty", "", "ok"]], ""],
                    ["image", ""],
                    [
                        "image",
                        [
                            "concat",
                            ["step", ["zoom"], "s-", 10, "l-"],
                            ["string", ["get", "tag"]],
                            "-",
                            ["match", ["coalesce", ["get", "sub"], "ok"], "ok", "ok", "x"],
                            ["global-state", "sfx"]
                        ]
                    ]
                ],
                ["image", ["concat", "n-", ["to-string", ["+", ["number", ["get", "n"], 0], 1]]]],
                ["image", ""]
            ]),
            &json!({"type": "resolvedImage"}),
            None,
        )
        .unwrap(),
    );
    let mut builder = ArchiveBuilder::default();
    let label_id = builder.expression(&label_expr).unwrap() as usize;
    let img_id = builder.expression(&img_expr).unwrap() as usize;
    let restored = round_trip(builder.finish()).restore().unwrap();
    assert_eq!(restored.expressions[label_id].explain().execution, ml_style_vm::analysis::ExecutionPath::Compiled);
    assert_eq!(restored.expressions[img_id].explain().execution, ml_style_vm::analysis::ExecutionPath::Compiled);

    let gs = ml_style_vm::GlobalState::from_values(&json!({"sfx": "-v2"})).unwrap();
    let avail = ["l-park-ok-v2".to_string(), "n-4".to_string()];
    for data in [
        json!({"tier": 1, "a": "Top", "b": "Sub", "k": "ok", "tag": "park", "sub": "ok", "n": 3}),
        json!({"tier": 2, "a": "Dot", "k": "empty", "tag": "park", "n": 3}),
        json!({"tier": 2, "k": "ok", "tag": 99, "n": 3}),
    ] {
        let Value::Object(props) = Value::from_json(&data) else { unreachable!() };
        let mut f = Feature::new(Properties::Object(props));
        f.geometry_type = Some(ml_style_vm::GeometryType::Point);
        let ctx =
            EvalContext::at_zoom(12.0).with_feature(&f).with_global_state(gs.clone()).with_available_images(&avail);
        for (a, b) in [
            (restored.expressions[label_id].try_evaluate(&ctx), label_expr.try_evaluate(&ctx)),
            (restored.expressions[img_id].try_evaluate(&ctx), img_expr.try_evaluate(&ctx)),
        ] {
            match (a, b) {
                (Ok(va), Ok(vb)) => assert!(va.structural_eq(&vb), "{va:?} != {vb:?}"),
                (Err(ea), Err(eb)) => assert_eq!(ea, eb),
                (x, y) => panic!("{x:?} != {y:?}"),
            }
        }
    }
}

#[test]
fn asymmetric_precomputed_color_ramp_survives_restore() {
    let swapped = Arc::new(
        ml_style_vm::compile_expression(
            &json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                10,
                [
                    "match",
                    ["global-state", "theme"],
                    "dark",
                    ["match", ["get", "k"], "a", "#112233", "#445566"],
                    "#778899"
                ],
                14,
                [
                    "match",
                    ["get", "k"],
                    "a",
                    ["match", ["global-state", "theme"], "dark", "#aabbcc", "#ddeeff"],
                    "#001122"
                ]
            ]),
            &json!({"type": "color"}),
            None,
        )
        .unwrap(),
    );
    let guarded = Arc::new(
        ml_style_vm::compile_expression(
            &json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                10,
                [
                    "match",
                    ["get", "k"],
                    "a",
                    ["case", ["all", ["==", ["get", "f"], true], [">", ["get", "n"], 5]], "#112233", "#445566"],
                    "#778899"
                ],
                14,
                [
                    "match",
                    ["get", "k"],
                    "a",
                    ["case", ["all", ["==", ["get", "f"], true], [">", ["get", "n"], 10]], "#aabbcc", "#ddeeff"],
                    "#001122"
                ]
            ]),
            &json!({"type": "color"}),
            None,
        )
        .unwrap(),
    );
    let mut builder = ArchiveBuilder::default();
    let id1 = builder.expression(&swapped).unwrap() as usize;
    let id2 = builder.expression(&guarded).unwrap() as usize;
    let restored = round_trip(builder.finish()).restore().unwrap();
    let gs = ml_style_vm::GlobalState::from_values(&json!({"theme": "dark"})).unwrap();
    for (orig, copy) in [(&swapped, &restored.expressions[id1]), (&guarded, &restored.expressions[id2])] {
        assert_eq!(copy.explain().execution, ml_style_vm::analysis::ExecutionPath::Compiled);
        for zoom in [8., 10., 12., 14., 16.] {
            for data in [
                json!({"k": "a", "f": true, "n": 7}),
                json!({"k": "a", "f": true, "n": 15}),
                json!({"k": "a", "f": false, "n": "bad"}),
                json!({"k": "b"}),
            ] {
                let Value::Object(props) = Value::from_json(&data) else { unreachable!() };
                let f = Feature::new(Properties::Object(props));
                let ctx = EvalContext::at_zoom(zoom).with_feature(&f).with_global_state(gs.clone());
                assert_eq!(copy.try_evaluate(&ctx).unwrap().to_json(), orig.try_evaluate(&ctx).unwrap().to_json());
            }
        }
    }
}

#[test]
fn color_classifications_survive_style_drop_and_archive_round_trip() {
    let step = json!(["step", ["id"], "red", 2, "blue", 4, "green"]);
    let nested = json!([
        "case",
        ["==", ["get", "kind"], "rail"],
        ["match", ["id"], [1, 2], "blue", "yellow"],
        ["step", ["number", ["id"], 3], "red", 2, "green"]
    ]);
    let doc = Style::parse_lenient(json!({"version":8,"layers":[
        {"id":"a","type":"fill","paint":{
            "fill-color":["match",["id"],["a","b"],"blue","c","yellow","red"],
            "fill-outline-color":step
        }},
        {"id":"b","type":"fill","paint":{"fill-color":step}},
        {"id":"c","type":"fill","paint":{"fill-color":nested}}
    ]}));
    let mut builder = ArchiveBuilder::default();
    builder.style(&doc).unwrap();
    let extract = |style: Style| {
        // An invalid step input for an outline falls back to null, which
        // cannot be represented by a palette of colors.
        let outline = style.layers()[0].paint("fill-outline-color");
        assert!(matches!(outline.evaluate(&EvalContext::at_zoom(0.)), Value::Null));
        assert!(outline.color_classification().is_none());
        [0, 1, 2].map(|i| style.layers()[i].paint("fill-color").color_classification().unwrap())
    };
    let original = extract(doc);
    let restored = extract(round_trip(builder.finish()).restore().unwrap().style.unwrap());
    for (a, b) in original.iter().zip(restored) {
        assert!(a.same_classes(&b));
        assert_eq!(a.palette(), b.palette());
        for kind in [Value::from("rail"), Value::from("road")] {
            let props = Arc::new(ml_style_vm::Object::from_iter([("kind".into(), kind)]));
            for id in [Value::from("b"), Value::from("c"), Value::from("other"), Value::Number(2.), Value::Number(5.)] {
                let feature = Feature::new(Properties::Object(props.clone())).with_id(id);
                assert_eq!(a.classify(&feature), b.classify(&feature));
            }
        }
    }
}
