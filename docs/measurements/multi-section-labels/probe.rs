use ml_style_vm::{
    EvalContext, Feature, MAX_BOUND_BYTES, Object, Properties, PropertyRef, TagTable, Value, compile_expression,
    value::{Formatted, FormattedSection},
};
use serde_json::json;
use std::{hint::black_box, sync::Arc, time::Instant};

fn text<'a>(p: &'a Properties, key: &str) -> Option<&'a str> {
    match p.get(key) {
        None | Some(PropertyRef::Null) => Some(""),
        Some(v) => v.as_str(),
    }
}

// Only valid for this four-section expression. Keep the empty section after the newline.
fn direct(p: &Properties, keys: [&str; 2]) -> Option<Value> {
    let a = text(p, keys[0])?;
    if a.len() > MAX_BOUND_BYTES - size_of::<Value>() {
        return None;
    }
    let b = text(p, keys[1])?;
    let section = |s: &str, scale| {
        let mut out = FormattedSection::default();
        out.text = s.to_owned();
        out.scale = scale;
        out
    };
    Some(Value::Formatted(Arc::new(Formatted::new(vec![
        section(a, Some(1.0)),
        section("\n", None),
        section("", None),
        section(if a == b { "" } else { b }, Some(0.75)),
    ]))))
}

fn features(width: usize) -> [Vec<Feature>; 2] {
    let mut keys: Vec<Arc<str>> = vec!["a".into(), "b".into()];
    keys.extend((0..width).map(|i| Arc::<str>::from(format!("extra-{i}"))));
    let mut objects = vec![];
    let mut values = vec![];
    let mut tags = vec![];
    let mut ranges = vec![];
    for i in 0..1024 {
        let a = Value::from(format!("A-{i}"));
        let b = Value::from(format!("B-{i}"));
        let pair = match i % 8 {
            0..=1 => [Some(a), Some(b)],
            2 => [Some(Value::from("山")), Some(b)],
            3 => [Some(a), Some(Value::from(format!("A-{i}")))],
            4 => [Some(a), None],
            5 => [Some(a), Some(Value::Null)],
            6 => [None, Some(b)],
            _ => [Some(Value::from("")), None],
        };
        let start = tags.len() as u32;
        let mut obj = Object::new();
        // Pad before the selected fields so positive object lookups come last.
        let padding = width.saturating_sub(pair.iter().flatten().count());
        for j in 0..padding {
            let v = Value::Number(j as f64);
            tags.extend([(j + 2) as u32, values.len() as u32]);
            obj.insert(keys[j + 2].clone(), v.clone());
            values.push(v);
        }
        for (j, v) in pair.into_iter().enumerate() {
            if let Some(v) = v {
                tags.extend([j as u32, values.len() as u32]);
                obj.insert(["a", "b"][j].into(), v.clone());
                values.push(v);
            }
        }
        objects.push(Feature::new(Properties::Object(obj.into())));
        ranges.push(start..tags.len() as u32);
    }
    let table = Arc::new(TagTable::new(keys, values, tags));
    let tagged = ranges.into_iter().map(|r| Feature::new(Properties::tags(table.clone(), r))).collect();
    [objects, tagged]
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

fn main() {
    let width = std::env::args().nth(1).map_or(0, |s| s.parse::<usize>().unwrap());
    assert!(width == 0 || (2..=256).contains(&width));
    let body = |a: serde_json::Value| {
        json!([
            "format", a, {"font-scale":1.0}, "\n", "",
            ["case", ["==", a, ["get","b"]], "", ["coalesce", ["get","b"], ""]], {"font-scale":0.75}
        ])
    };
    let input = json!(["let", "v", ["get", "a"], body(json!(["var", "v"]))]);
    let inline = body(json!(["get", "a"]));
    let expressions = [input, inline].map(|e| compile_expression(&e, &json!({"type":"formatted"}), None).unwrap());
    let keys = black_box(["a", "b"]);
    for (name, rows) in ["object", "tags"].into_iter().zip(features(width)) {
        let [mut original, mut inlined] = expressions.each_ref().map(|e| e.scan());
        let mut ctx = EvalContext::at_zoom(14.);
        for row in &rows {
            ctx.set_feature(row);
            let expected = original.try_evaluate(&ctx).unwrap();
            assert!(expected.structural_eq(&inlined.try_evaluate(&ctx).unwrap()));
            assert!(expected.structural_eq(&direct(&row.properties, keys).unwrap()));
        }
        let mut times = [vec![], vec![], vec![]];
        for round in 0..51 {
            for offset in 0..3 {
                let method = (round + offset) % 3;
                let mut ctx = EvalContext::at_zoom(14.);
                let mut scan = expressions[usize::from(method == 1)].scan();
                let start = Instant::now();
                for _ in 0..16 {
                    for row in &rows {
                        ctx.set_feature(row);
                        black_box(if method == 2 {
                            direct(&row.properties, keys).unwrap_or_else(|| scan.evaluate(&ctx))
                        } else {
                            scan.evaluate(&ctx)
                        });
                    }
                }
                let ns = start.elapsed().as_secs_f64() * 1e9 / (16 * rows.len()) as f64;
                if round >= 12 {
                    times[method].push(ns);
                }
            }
        }
        for (method, group) in ["let", "inline", "direct"].into_iter().zip(&times) {
            let change = median(group.iter().zip(&times[0]).map(|(t, b)| 100.0 * (t / b - 1.)).collect());
            println!("{name} {method} {:.1} ns {change:+.1}%", median(group.clone()));
        }
    }
}
