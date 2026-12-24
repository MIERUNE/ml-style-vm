//! MVT to typed output experiment. Hosted by boundary.ts.
fn main() {}

#[cfg(target_arch = "wasm32")]
#[path = "support/mvt.rs"]
mod mvt;

#[cfg(target_arch = "wasm32")]
mod wasm {
    use super::mvt;
    use ml_style_vm::{EvalContext, Value, internal_testing::Matcher, plan::PropertyPlan, style::Style};
    use serde_json::Value as J;

    #[link(wasm_import_module = "bench")]
    unsafe extern "C" {
        fn read(ptr: *mut u8, len: usize);

        fn transfer(ptr: *mut u8, len: usize);
        fn now() -> f64;
        fn javascript();
        fn receive(
            numbers: *const f32,
            n: usize,
            colors: *const f32,
            c: usize,
            text: *const u8,
            t: usize,
            ends: *const u32,
            e: usize,
            ids: *const u32,
            i: usize,
        );
        fn sample(copy: f64, decode: f64, build: f64, eval: f64, output: f64, total: f64);
    }

    #[derive(Default)]
    struct Buffers {
        numbers: Vec<f32>,
        colors: Vec<f32>,
        text: Vec<u8>,
        ends: Vec<u32>,
        ids: Vec<u32>,
    }
    impl Buffers {
        fn pack(&mut self, values: &[Value]) {
            self.numbers.clear();
            self.colors.clear();
            self.text.clear();
            self.ends.clear();
            for v in values {
                match v {
                    Value::Number(x) => self.numbers.push(*x as f32),
                    Value::Color(c) => self.colors.extend(c.premultiplied_rgba().map(|x| x as f32)),
                    Value::String(s) => {
                        self.text.extend(s.as_bytes());
                        self.ends.push(self.text.len() as u32);
                    }
                    Value::Formatted(f) => {
                        for s in &f.sections {
                            self.text.extend(s.text.as_bytes());
                        }
                        self.ends.push(self.text.len() as u32);
                    }
                    _ => panic!("unsupported output"),
                }
            }
            // All views are consumed synchronously before buffers can change.
            unsafe {
                receive(
                    self.numbers.as_ptr(),
                    self.numbers.len(),
                    self.colors.as_ptr(),
                    self.colors.len(),
                    self.text.as_ptr(),
                    self.text.len(),
                    self.ends.as_ptr(),
                    self.ends.len(),
                    self.ids.as_ptr(),
                    self.ids.len(),
                )
            }
        }
    }
    struct Group<'a> {
        name: &'a str,
        layers: Vec<&'a ml_style_vm::style::Layer>,
        plans: Vec<(PropertyPlan, PropertyPlan, PropertyPlan)>,
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn run(len: usize, offset: usize, warmup: i32, rounds: i32) {
        let mut bytes = vec![0; len];
        // SAFETY: the host fills exactly len bytes synchronously.
        unsafe { read(bytes.as_mut_ptr(), len) };
        let input: J = serde_json::from_slice(&bytes[..offset]).unwrap();
        let tile = mvt::Input::decode(
            &bytes[offset..],
            input["source"].as_str().unwrap().into(),
            input["zoom"].as_f64().unwrap(),
        );
        let style = Style::parse_lenient(input["style"].clone());
        let mut groups = vec![];
        for spec in input["groups"].as_array().unwrap() {
            let Some(_) = tile.layers.get(spec["name"].as_str().unwrap()) else { continue };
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
                    (plan("fixed"), plan("dynamic"), plan("upper"))
                })
                .collect();
            groups.push(Group { name: spec["name"].as_str().unwrap(), layers, plans });
        }

        let clock = || unsafe { now() };
        let ctx = EvalContext::at_zoom(tile.zoom);
        let upper = EvalContext::at_zoom(tile.zoom + 1.);
        let mut out = Buffers::default();
        let mut values = Vec::new();
        let raw = &mut bytes[offset..];
        for i in -warmup..rounds {
            if i % 2 == 0 {
                unsafe { javascript() }
            }
            let start = clock();
            unsafe { transfer(raw.as_mut_ptr(), raw.len()) }
            let copied = clock();
            let mut decoded = 0.;
            let fresh = mvt::Input::decode_timed(raw, tile.source.clone(), tile.zoom, || decoded = clock());
            let built = clock();
            out.ids.clear();
            for g in &groups {
                let features = &fresh.layers[g.name];
                let matcher = Matcher::new(g.layers.iter().copied()).unwrap();
                let matches = matcher
                    .scan(ctx.environment())
                    .evaluate_many(features, |f| (&f.properties, f.geometry_type.unwrap()));
                for (j, (fixed, dynamic, next)) in g.plans.iter().enumerate() {
                    let ids = matches.features(j);
                    out.ids.push(ids.len() as u32);
                    out.ids.extend(ids.iter().map(|&x| x as u32));
                    if fixed.output_count() > 0 {
                        values.extend_from_slice(fixed.scan(ctx.environment()).evaluate(None).unwrap());
                    }
                    for (plan, env) in [(dynamic, ctx.environment()), (next, upper.environment())] {
                        if plan.output_count() == 0 || ids.is_empty() {
                            continue;
                        }
                        let mut scan = plan.scan(env);
                        for &id in ids {
                            values.extend_from_slice(scan.evaluate(&features[id]).unwrap());
                        }
                    }
                }
            }
            let evaluated = clock();
            out.pack(&values);
            values.clear();
            drop(fresh);
            let end = clock();
            if i % 2 != 0 {
                unsafe { javascript() }
            }
            unsafe {
                sample(
                    copied - start,
                    decoded - copied,
                    built - decoded,
                    evaluated - built,
                    end - evaluated,
                    end - start,
                )
            }
        }
    }
}
