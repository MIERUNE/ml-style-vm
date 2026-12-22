//! A bounded style grammar shared by proptest and the document libFuzzer target.
//! Inputs describe valid layer relationships. Shrinking cannot leave dangling refs.
use ml_style_vm::{
    Environment, Feature, Object, Properties, Value,
    plan::LayerPlan,
    style::{Layout, Paint, Property, Style, StyleCompiler, optimize},
};
use serde_json::{Value as Json, json};

#[derive(Clone, Copy)]
struct Line {
    id: usize,
    parent: usize,
    class: u8,
    cap: &'static str,
    min_zoom: u8,
    width: u8,
    step: bool,
}

impl Line {
    fn declaration(self, stop: u8) -> Json {
        let width = json!([
            "+",
            self.width,
            ["number", ["global-state", "base"], 0],
            ["case", ["boolean", ["feature-state", "hover"], false], 2, 0]
        ]);
        let width = if self.step { json!(["step", ["zoom"], width, stop, ["+", width, 1]]) } else { width };
        let mut layer = json!({"id":format!("l{}",self.id), "paint":{"line-width":width}});
        if self.parent == self.id {
            layer["type"] = json!("line");
            layer["source"] = json!("roads");
            layer["minzoom"] = json!(self.min_zoom);
            layer["filter"] = json!(["==", ["get", "class"], self.class]);
            layer["layout"] = json!({"line-cap": self.cap});
        } else {
            layer["ref"] = json!(format!("l{}", self.parent));
            // Force a real constant fold on a layer whose type is inherited.
            layer["paint"]["line-gap-width"] = json!(["+", self.width, 1]);
        }
        layer
    }
}

// Every input has 1–3 roots and 1–3 children. A child inherits its direct
// parent's filter, layout and zoom bounds but owns its paint declaration.
fn lines(input: &[u8; 12], edited: bool) -> Vec<Line> {
    let roots = 1 + usize::from(input[0] % 3);
    let copies = 1 + usize::from(input[1] % 3);
    let mut lines = Vec::new();
    for id in 0..roots + copies {
        let bits = input[4 + id];
        let parent = if id < roots { id } else { usize::from(bits >> 4) % roots };
        let inherited = input[4 + parent] ^ if edited && parent == 0 { input[10] } else { 0 };
        lines.push(Line {
            id,
            parent,
            class: inherited & 1,
            cap: if inherited & 2 == 0 { "butt" } else { "round" },
            min_zoom: (inherited >> 2) % 3,
            width: (bits & 7) + if edited && id == roots { 1 } else { 0 },
            step: bits & 8 != 0,
        });
    }
    if (input[11] & 1 != 0) ^ (edited && input[11] & 2 != 0) {
        lines.reverse();
    }
    lines.rotate_left(usize::from(input[11] >> 2) % (roots + copies));
    lines
}

// Derive expected groups and values directly from the generated parameters.
// A bug shared by fresh compilation and archive restoration must still fail.
fn check(style: &Style, lines: &[Line], base: u8, stop: u8, path: &str) {
    assert_eq!(style.layers().len(), lines.len(), "{path}");
    assert_eq!(style.global_state().values()["base"].as_f64(), Some(f64::from(base)), "{path} state");
    for (layer, line) in style.layers().iter().zip(lines) {
        let same = |other: &Line| other.cap == line.cap && other.class == line.class;
        let layout = lines.iter().position(same).unwrap();
        let group = lines.iter().position(|l| same(l) && l.min_zoom == line.min_zoom).unwrap();
        assert_eq!(layer.id(), format!("l{}", line.id), "{path}");
        assert_eq!(layer.layout_group_index(), layout, "{path} layout {}", layer.id());
        assert_eq!(layer.layout_zoom_group_index(), group, "{path} zoom group {}", layer.id());
    }
    // A low stop can leave all layers hidden. Always visit a zoom above every minzoom.
    for zoom in [f64::from(stop) - 0.5, f64::from(stop), 16.5] {
        let env = Environment::at_zoom(zoom);
        let mut visible = Vec::new();
        for (layer, line) in style.layers().iter().zip(lines) {
            let hidden = zoom < f64::from(line.min_zoom);
            assert_eq!(layer.is_hidden(&env.context()), hidden, "{path} visibility {}", layer.id());
            if !hidden {
                visible.push((layer, line));
            }
        }
        let keys: [Property; 3] = [Layout::LineCap.into(), Paint::LineWidth.into(), Paint::LineGapWidth.into()];
        let plan = LayerPlan::new(visible.iter().map(|&(layer, _)| layer), keys).unwrap();
        let mut scan = plan.scan(&env);
        for class in [0u8, 1] {
            let Value::Object(props) = Value::from_json(&json!({"class":class})) else { unreachable!() };
            let feature = Feature::new(Properties::Object(props));
            for hover in [None, Some(true), Some(false), None] {
                let mut state = Object::new();
                if let Some(value) = hover {
                    state.insert("hover".into(), Value::Bool(value));
                }
                let ctx = env.context().with_feature(&feature).with_feature_state(&state);
                let mut expected = Vec::new();
                for (i, &(layer, line)) in visible.iter().enumerate() {
                    let hit = class == line.class;
                    assert_eq!(layer.filter().unwrap().evaluate(&ctx).is_truthy(), hit, "{path} filter {}", layer.id());
                    let increment = u8::from(line.step && zoom >= f64::from(stop));
                    let width = f64::from(line.width + base + 2 * u8::from(hover == Some(true)) + increment);
                    assert_eq!(
                        layer.paint(Paint::LineWidth).try_evaluate(&ctx).unwrap().as_f64(),
                        Some(width),
                        "{path} paint {} z={zoom} hover={hover:?}",
                        layer.id()
                    );
                    if hit {
                        let gap = if line.parent == line.id { 0.0 } else { f64::from(line.width + 1) };
                        expected.push((i, line.cap, width, gap));
                    }
                }
                let mut hits = 0;
                scan.evaluate_with_state(&feature, &state, |i, row| {
                    let (index, cap, width, gap) = expected[hits];
                    assert_eq!(
                        (i, row.len(), row[0].as_str(), row[1].as_f64(), row[2].as_f64()),
                        (index, 3, Some(cap), Some(width), Some(gap)),
                        "{path} scan z={zoom} class={class} hover={hover:?}"
                    );
                    hits += 1;
                })
                .unwrap();
                assert_eq!(hits, expected.len(), "{path} matches at z={zoom}");
            }
        }
    }
}

pub fn exercise(input: [u8; 12]) {
    let mut compiler = StyleCompiler::default();
    let stop = 1 + input[2] % 16;
    for edited in [false, true, false] {
        let lines = lines(&input, edited);
        let base = (input[3] & 7) + u8::from(edited);
        let mut doc = json!({"version":8, "state":{"base":{"default":base}},
            "sources":{"roads":{"type":"geojson","data":{"type":"FeatureCollection","features":[]}}},
            "layers":lines.iter().map(|line| line.declaration(stop)).collect::<Vec<_>>()});
        let fresh = Style::parse(doc.clone()).unwrap();
        check(&fresh, &lines, base, stop, "fresh");
        let incremental = compiler.compile(&doc).into_result().unwrap();
        check(&incremental, &lines, base, stop, "incremental");
        #[cfg(feature = "archive")]
        {
            let bytes = incremental.to_archive().unwrap().to_bytes().unwrap();
            let archive = ml_style_vm::archive::Archive::from_bytes(&bytes).unwrap();
            check(&Style::from_archive(archive).unwrap(), &lines, base, stop, "archive");
        }
        let refs = lines.iter().filter(|l| l.id != l.parent).count();
        assert_eq!(optimize(&mut doc), refs, "fold each ref layer's gap width");
        assert_eq!(optimize(&mut doc), 0);
        check(&Style::parse(doc).unwrap(), &lines, base, stop, "optimized");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn document_revisions_match_model(input in any::<[u8; 12]>()) { exercise(input); }
    }

    #[test]
    fn forward_refs_and_reordered_layers() {
        exercise([2, 2, 0, 1, 0, 4, 3, 8, 24, 40, 7, 3]);
    }
}
