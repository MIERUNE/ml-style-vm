use ml_style_vm::style::{LayerEdit, LayerEditor};
use serde_json::{Value as J, json};
use std::{cell::RefCell, hint::black_box};

fn main() {}

thread_local! {
    static STATE: RefCell<Option<(J, LayerEditor)>> = const { RefCell::new(None) };
}

#[unsafe(no_mangle)]
pub fn setup(count: usize, readers: usize) {
    let layers: Vec<_> = (0..count)
        .map(|i| {
            let width =
                if i < readers { json!(["global-state", if i == 0 { "hot" } else { "rest" }]) } else { json!(1) };
            json!({
                "id": i.to_string(), "type": "line", "source": "s",
                "filter": ["==", ["get", "rank"], i], "paint": {"line-width": width}
            })
        })
        .collect();
    let doc = json!({
        "version": 8, "sources": {"s": {"type": "geojson", "data": {}}},
        "state": {"hot": {"default": 1}, "rest": {"default": 1}}, "layers": layers
    });
    let editor = LayerEditor::new(&doc).unwrap();
    STATE.with_borrow_mut(|s| *s = Some((doc, editor)));
}

#[unsafe(no_mangle)]
pub fn run(op: u32, repetitions: usize) -> usize {
    STATE.with_borrow_mut(|s| {
        let (doc, ed) = s.as_mut().unwrap();
        let mut result = 0;
        for i in 0..repetitions {
            let even = i % 2 == 0;
            let change = match op {
                0 => {
                    result += black_box(LayerEditor::new(doc).unwrap()).layers().len();
                    continue;
                }
                1 => ed.set_state_default("hot", if even { 2 } else { 1 }),
                2 => ed.move_layer("0", if even { None } else { Some("1") }),
                3 => ed.set_paint_property(
                    "0",
                    "line-width",
                    if even { json!(2) } else { json!(["global-state", "hot"]) },
                ),
                4 => {
                    if even {
                        ed.add_layer(json!({"id":"pin","type":"circle","source":"s"}), Some("0"))
                    } else {
                        ed.remove_layer("pin")
                    }
                }
                5 => ed.set_state_default("rest", if even { 2 } else { 1 }),
                6 => ed.apply_edits((0..128).map(|j| {
                    LayerEdit::paint(
                        doc["layers"][j]["id"].as_str().unwrap(),
                        "line-width",
                        if even { json!(2) } else { json!(["global-state", if j == 0 { "hot" } else { "rest" }]) },
                    )
                })),
                _ => unreachable!(),
            }
            .unwrap();
            result += black_box(change).affected().len();
        }
        result
    })
}
