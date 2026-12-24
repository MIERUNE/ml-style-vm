//! Tile evaluation on decoded MVT dictionaries. Hosted by renderer.ts.
fn main() {}

#[cfg(target_arch = "wasm32")]
#[path = "support/mvt.rs"]
mod mvt;

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::mvt;
    use ml_style_vm::{EvalContext, Value, internal_testing::Matcher, plan::PropertyPlan, style::Style};
    use serde_json::{Value as J, json};
    use std::hint::black_box;

    #[link(wasm_import_module = "bench")]
    unsafe extern "C" {
        fn read(ptr: *mut u8, len: usize);
        fn verify(tile: usize, ptr: *const u8, len: usize);
        fn now() -> f64;
        fn javascript();
        fn sample(filter: f64, total: f64);
    }

    struct Group<'a> {
        name: &'a str,
        layers: Vec<&'a ml_style_vm::style::Layer>,
        plans: Vec<(PropertyPlan, PropertyPlan)>,
    }

    fn pass<const CHECK: bool>(groups: &[Group], tiles: &[mvt::Input]) -> (f64, f64) {
        // Share matcher caches across tiles, never across repetitions of the same traversal.
        let matchers: Vec<_> = groups.iter().map(|g| Matcher::new(g.layers.iter().copied()).unwrap()).collect();
        let mut filter = 0.;
        let mut total = 0.;
        for (index, tile) in tiles.iter().enumerate() {
            let (f, t) = evaluate_tile::<CHECK>(groups, &matchers, index, tile);
            filter += f;
            total += t;
        }
        (filter, total)
    }

    fn evaluate_tile<const CHECK: bool>(
        groups: &[Group],
        matchers: &[Matcher],
        index: usize,
        tile: &mvt::Input,
    ) -> (f64, f64) {
        let ctx = EvalContext::at_zoom(tile.zoom);
        let env = ctx.environment();
        let active: Vec<_> =
            groups.iter().zip(matchers).filter_map(|(g, m)| Some((g, m, tile.layers.get(g.name)?))).collect();
        let start = unsafe { now() };
        let matches: Vec<_> = active
            .iter()
            .map(|(_, m, features)| m.scan(env).evaluate_many(features, |f| (&f.properties, f.geometry_type.unwrap())))
            .collect();
        let split = unsafe { now() };
        for ((g, _, features), m) in active.iter().zip(&matches) {
            let mut rows = vec![];
            for (i, (fixed, dynamic)) in g.plans.iter().enumerate() {
                let ids = m.features(i);
                let mut constants = (fixed.output_count() > 0).then(|| fixed.scan(env));
                let once = match &mut constants {
                    Some(scan) => black_box(scan.evaluate(None).unwrap()),
                    None => &[],
                };
                let mut results = vec![];
                if dynamic.output_count() > 0 && !ids.is_empty() {
                    let mut scan = dynamic.scan(env);
                    for &id in ids {
                        let values = black_box(scan.evaluate(&features[id]).unwrap());
                        if CHECK {
                            results.push(values.iter().map(Value::to_json).collect::<Vec<_>>());
                        }
                    }
                }
                if CHECK {
                    rows.push(json!([ids, once.iter().map(Value::to_json).collect::<Vec<_>>(), results]));
                }
            }
            if CHECK {
                let features = features
                    .iter()
                    .map(|f| {
                        json!({
                            "type": f.geometry_type.unwrap() as u8,
                            "id": f.id.as_ref().map(Value::to_json),
                            "properties": Value::Object(f.properties.to_object()).to_json()
                        })
                    })
                    .collect::<Vec<_>>();
                let data = serde_json::to_vec(&(g.name, features, rows)).unwrap();
                unsafe { verify(index, data.as_ptr(), data.len()) };
            }
        }
        drop(matches);
        (split - start, unsafe { now() } - start)
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn run(len: usize, offset: usize, warmup: i32, rounds: i32) {
        let mut bytes = vec![0; len];
        // SAFETY: the host fills exactly len bytes synchronously.
        unsafe { read(bytes.as_mut_ptr(), len) };
        let input: J = serde_json::from_slice(&bytes[..offset]).unwrap();
        let mut remaining = &bytes[offset..];
        let mut tiles = vec![];
        for size in input["tileSizes"].as_array().unwrap() {
            let (raw, rest) = remaining.split_at(size.as_u64().unwrap().try_into().unwrap());
            tiles.push(mvt::Input::decode(
                raw,
                input["source"].as_str().unwrap().into(),
                input["zoom"].as_f64().unwrap(),
            ));
            remaining = rest;
        }
        assert!(remaining.is_empty());
        drop(bytes);
        let style = Style::parse_lenient(input["style"].clone());
        let mut groups = vec![];
        for spec in input["groups"].as_array().unwrap() {
            let name = spec["name"].as_str().unwrap();
            let Some(tile) = tiles.iter().find(|t| t.layers.contains_key(name)) else { continue };
            let entries = spec["layers"].as_array().unwrap();
            let layers: Vec<_> =
                entries.iter().map(|e| style.layers().iter().find(|l| l.id() == e["id"]).unwrap()).collect();

            let plans = layers
                .iter()
                .zip(entries)
                .map(|(l, e)| {
                    assert_eq!(l.source(), Some(tile.source.as_str()));
                    assert!(!l.needs_geometry() && !l.is_hidden(&EvalContext::at_zoom(tile.zoom)));
                    let plan = |k: &str| {
                        PropertyPlan::new(e[k].as_array().unwrap().iter().map(|p| {
                            let name = p[1].as_str().unwrap();
                            if p[0] == "paint" { l.paint(name) } else { l.layout(name) }
                        }))
                    };
                    (plan("fixed"), plan("dynamic"))
                })
                .collect();
            groups.push(Group { name, layers, plans });
        }
        pass::<true>(&groups, &tiles);
        for i in -warmup..rounds {
            if i % 2 == 0 {
                unsafe { javascript() }
            };
            let (filter, total) = pass::<false>(&groups, &tiles);
            if i % 2 != 0 {
                unsafe { javascript() }
            };
            unsafe { sample(filter, total) };
        }
    }
}
