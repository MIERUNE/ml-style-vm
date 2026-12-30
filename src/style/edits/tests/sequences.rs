//! Apply batches to a plain JSON document independently of the editor's order and cache machinery.
use super::*;
use proptest::prelude::*;

const IDS: [&str; 3] = ["test-line-a", "test-line-b", "test-line-c"];
// Two peers share a layout. The third layer owns a source that comes and goes with it.
const EXTRA: &str = IDS[2];
const SOURCE: &str = "test-lines";
const KEY: &str = "test-visibility";

fn line(id: &str) -> J {
    let source = if id == EXTRA { EXTRA } else { SOURCE };
    json!({"id":id, "type":"line", "source":source, "filter":true,
        "layout":{"visibility":["global-state",KEY]}, "paint":{"line-width":2}})
}

#[derive(Clone, Debug)]
enum Change {
    Toggle,
    Replace,
    Width(u8),
    Cap(u8),
    Filter(bool),
    Zoom(u8),
    Visibility(Option<bool>),
}

#[derive(Clone, Debug)]
struct Batch {
    from: usize,
    to: usize,
    id: &'static str,
    change: Change,
    reject: bool,
}

fn batches() -> impl Strategy<Value = Vec<Batch>> {
    let change = prop_oneof![
        Just(Change::Toggle),
        Just(Change::Replace),
        (0..6u8).prop_map(Change::Width),
        (0..3u8).prop_map(Change::Cap),
        any::<bool>().prop_map(Change::Filter),
        (0..10u8).prop_map(Change::Zoom),
        prop::option::of(any::<bool>()).prop_map(Change::Visibility),
    ];
    prop::collection::vec(
        (any::<usize>(), any::<usize>(), prop::sample::select(&IDS[..]), change, prop::bool::weighted(0.2))
            .prop_map(|(from, to, id, change, reject)| Batch { from, to, id, change, reject }),
        1..9,
    )
}

fn check(mut doc: J, batches: &[Batch]) {
    doc["sources"][SOURCE] = json!({"type":"geojson","data":"points.json"});
    doc["state"][KEY] = json!({"default":"visible"});
    doc["layers"].as_array_mut().unwrap().extend([line(IDS[0]), line(IDS[1])]);
    let mut editor = LayerEditor::new(&doc).unwrap();

    for batch in batches {
        let mut next = doc.clone();
        let layers = next["layers"].as_array_mut().unwrap();
        let mut previous: Vec<_> = (0..layers.len()).map(Some).collect();
        // The destination is the insertion index *after* removing the moving layer.
        let from = batch.from % layers.len();
        let to = batch.to % layers.len();
        let moving = layers.remove(from);
        let old = previous.remove(from);
        // Borrow names from the original document so later edits can mutate the candidate.
        let anchor = doc["layers"][if to < from { to } else { to + 1 }]["id"].as_str();
        let mut edits = vec![LayerEdit::move_layer(doc["layers"][from]["id"].as_str().unwrap(), anchor)];
        layers.insert(to, moving);
        previous.insert(to, old);

        let id = batch.id;
        let index = layers.iter().position(|l| l["id"] == id);
        match (index, &batch.change) {
            (None, _) | (_, Change::Replace | Change::Toggle) => {
                // Deliberately register the source last and remove it first.
                if let Some(i) = index {
                    if id == EXTRA {
                        edits.push(LayerEdit::remove_source(EXTRA));
                    }
                    edits.push(LayerEdit::remove_layer(id));
                    layers.remove(i);
                    previous.remove(i);
                }
                if index.is_none() || matches!(batch.change, Change::Replace) {
                    edits.push(LayerEdit::add_layer(line(id), None));
                    layers.push(line(id));
                    previous.push(None);
                    if id == EXTRA {
                        edits.push(add_geojson(EXTRA, false));
                        next["sources"][EXTRA] = json!({"type":"geojson","data":"points.json","lineMetrics":false});
                    }
                } else if id == EXTRA {
                    next["sources"].as_object_mut().unwrap().remove(EXTRA);
                }
            }
            (Some(i), Change::Width(width)) => {
                edits.push(LayerEdit::paint(id, Paint::LineWidth, *width));
                layers[i]["paint"]["line-width"] = json!(width);
            }
            (Some(i), Change::Cap(cap)) => {
                let value = ["butt", "round", "square"][*cap as usize];
                edits.push(LayerEdit::layout(id, Layout::LineCap, value));
                layers[i]["layout"]["line-cap"] = json!(value);
            }
            (Some(i), Change::Filter(value)) => {
                edits.push(LayerEdit::filter(id, *value));
                layers[i]["filter"] = json!(value);
            }
            (Some(i), Change::Zoom(min)) => {
                edits.push(LayerEdit::zoom_range(id, Some(f64::from(*min)), None));
                layers[i]["minzoom"] = json!(min);
            }
            (Some(_), Change::Visibility(Some(visible))) => {
                let value = if *visible { "visible" } else { "none" };
                edits.push(LayerEdit::set_state_default(KEY, value));
                next["state"][KEY] = json!({"default": value});
            }
            (Some(_), Change::Visibility(None)) => {
                edits.push(LayerEdit::remove_state_declaration(KEY));
                if let Some(state) = next["state"].as_object_mut() {
                    state.remove(KEY);
                }
            }
        }

        if batch.reject {
            let mut bad = line("invalid-line");
            bad["paint"]["line-width"] = json!(-1);
            next["layers"].as_array_mut().unwrap().push(bad.clone());
            edits.push(LayerEdit::add_layer(bad, None));
            let errors = editor.apply_edits(edits).unwrap_err();
            let expected: Vec<_> =
                validation::validate(&next).into_iter().filter(|d| d.severity == Severity::Error).collect();
            assert!(!expected.is_empty());
            assert_eq!(&*errors, expected.as_slice());
        } else {
            let changes = editor.apply_edits(edits).unwrap();
            for (i, old) in previous.into_iter().enumerate() {
                assert_eq!(changes.previous_index(i), old);
                // Width is the only paint declaration edited by this generator.
                // Compare by identity even after reordering or reusing an ID.
                let width_changed = old.is_some_and(|j| {
                    doc["layers"][j]["paint"]["line-width"] != next["layers"][i]["paint"]["line-width"]
                });
                assert!(changes.changed_paint_properties(i).eq(width_changed.then_some("line-width")));
            }
            doc = next;
        }
        // A rejected batch must leave the previous revision available for the next batch.
        assert_eq!(editor.sources.contains_key(EXTRA), doc["sources"].get(EXTRA).is_some());
        assert_eq!(
            editor.state_defaults().values().get(KEY).map(crate::Value::to_json),
            doc["state"].get(KEY).and_then(|d| d.get("default")).cloned()
        );
        compare(&editor, &doc);
        for (i, layer) in doc["layers"].as_array().unwrap().iter().enumerate() {
            assert_eq!(editor.layer_index(layer["id"].as_str().unwrap()), Some(i));
        }
    }
}

proptest! {
    #[test]
    fn batches_match_fresh_compilation(steps in batches()) {
        check(json!({"version":8, "sources":{}, "layers":[{"id":"base","type":"background"}]}), &steps);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(4))]
    #[test]
    #[ignore = "set ML_STYLE_FIXTURES to the directory matching benches/styles.sha256"]
    fn batches_on_public_styles(steps in batches()) {
        let dir = std::path::PathBuf::from(std::env::var_os("ML_STYLE_FIXTURES").unwrap());
        for name in ["liberty.json","americana.json"] {
            let bytes = std::fs::read(dir.join(name)).unwrap();
            check(serde_json::from_slice(&bytes).unwrap(), &steps);
        }
    }
}
