//! Where a retained StyleCompiler spends time on structural revisions.
//! cargo run --release --example structural_probe -- <style.json>
use ml_style_vm::source::Source;
use ml_style_vm::style::{LayerEdit, LayerEditor, StyleCompiler};
use serde_json::{Value as J, json};

// Thread CPU time excludes preemption on a loaded machine.
fn cpu_us() -> f64 {
    #[repr(C)]
    struct Timespec {
        sec: i64,
        nsec: i64,
    }
    unsafe extern "C" {
        fn clock_gettime(clock: i32, tp: *mut Timespec) -> i32;
    }
    #[cfg(target_os = "macos")]
    const CLOCK_THREAD_CPUTIME_ID: i32 = 16;
    #[cfg(not(target_os = "macos"))]
    const CLOCK_THREAD_CPUTIME_ID: i32 = 3;
    let mut t = Timespec { sec: 0, nsec: 0 };
    unsafe { clock_gettime(CLOCK_THREAD_CPUTIME_ID, &mut t) };
    t.sec as f64 * 1e6 + t.nsec as f64 / 1e3
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.total_cmp(b));
    v[v.len() / 2]
}

fn time(mut f: impl FnMut()) -> f64 {
    for _ in 0..10 {
        f();
    }
    median(
        (0..60)
            .map(|_| {
                let t = cpu_us();
                f();
                cpu_us() - t
            })
            .collect(),
    )
}

fn main() {
    let path = std::env::args().nth(1).expect("style path");
    let base: J = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
    let count = base["layers"].as_array().unwrap().len();
    let mut added = base.clone();
    added["sources"]["overlay"] = json!({"type": "geojson", "data": {"type": "FeatureCollection", "features": []}});
    added["layers"].as_array_mut().unwrap().push(json!({
        "id": "overlay-point", "type": "circle", "source": "overlay",
        "paint": {"circle-color": "#f00", "circle-radius": 6}
    }));
    let mut moved = base.clone();
    {
        let layers = moved["layers"].as_array_mut().unwrap();
        let layer = layers.remove(5);
        layers.insert(count - 6, layer);
    }
    let fresh = time(|| {
        let _ = std::hint::black_box(StyleCompiler::new().compile(&base));
    });
    let mut compiler = StyleCompiler::new();
    let _ = compiler.compile(&base);
    let same = time(|| {
        let _ = std::hint::black_box(compiler.compile(&base));
    });
    let mut flip = false;
    let toggle = time(|| {
        flip = !flip;
        let _ = std::hint::black_box(compiler.compile(if flip { &added } else { &base }));
    });
    let mut flip = false;
    let reorder = time(|| {
        flip = !flip;
        let _ = std::hint::black_box(compiler.compile(if flip { &moved } else { &base }));
    });
    let layers = base["layers"].as_array().unwrap();
    let mut editor = LayerEditor::new(&base).unwrap();
    let id = layers[5]["id"].as_str().unwrap();
    let forward = layers[count - 5]["id"].as_str().unwrap();
    let back = layers[6]["id"].as_str().unwrap();
    for (anchor, target) in [(forward, &moved), (back, &base)] {
        editor.move_layer(id, Some(anchor)).unwrap();
        let reference = LayerEditor::new(target).unwrap();
        for (a, b) in editor.layers().iter().zip(reference.layers().iter()) {
            assert_eq!(a.id(), b.id());
            assert_eq!(a.layout_group_index(), b.layout_group_index());
            assert_eq!(a.layout_zoom_group_index(), b.layout_zoom_group_index());
        }
    }
    let mut flip = false;
    let move_edit = time(|| {
        flip = !flip;
        let anchor = if flip { forward } else { back };
        std::hint::black_box(editor.move_layer(id, Some(anchor)).unwrap());
    });
    let overlay = Source::parse("overlay", added["sources"]["overlay"].clone()).unwrap();
    let mount = |editor: &mut LayerEditor, present: bool| {
        if present {
            editor.apply_edits([
                LayerEdit::add_layer(added["layers"][count].clone(), None),
                LayerEdit::add_source("overlay", &overlay).unwrap(),
            ])
        } else {
            editor.apply_edits([
                LayerEdit::remove_source("overlay"),
                LayerEdit::remove_layer("overlay-point"),
            ])
        }
        .unwrap()
    };
    let mut member = LayerEditor::new(&base).unwrap();
    for (present, target) in [(true, &added), (false, &base)] {
        mount(&mut member, present);
        let reference = LayerEditor::new(target).unwrap();
        assert_eq!(member.layers().len(), reference.layers().len());
        for (a, b) in member.layers().iter().zip(reference.layers().iter()) {
            assert_eq!(a.id(), b.id());
            assert_eq!(a.layout_group_index(), b.layout_group_index());
            assert_eq!(a.layout_zoom_group_index(), b.layout_zoom_group_index());
        }
    }
    let mut flip = false;
    let membership = time(|| {
        flip = !flip;
        std::hint::black_box(mount(&mut member, flip));
    });
    let copy = layers.clone();
    let compare = time(|| {
        std::hint::black_box(layers.iter().zip(&copy).filter(|(a, b)| a == b).count());
    });
    // One compiled layer through the existing editor approximates the per-layer cost of an insertion.
    let mut editor = LayerEditor::new(&added).unwrap();
    let mut radius = 6.0;
    let edit = time(|| {
        radius = if radius == 6.0 { 7.0 } else { 6.0 };
        let _ = std::hint::black_box(editor.apply_edits([LayerEdit::paint("overlay-point", "circle-radius", radius)]));
    });
    let mut small = added.clone();
    small["state"]["overlay-size"] = json!({"default":6});
    small["layers"][count]["paint"]["circle-radius"] = json!(["global-state", "overlay-size"]);
    let mut large = small.clone();
    large["state"]["overlay-size"]["default"] = json!(7);
    let mut retained = StyleCompiler::new();
    let _ = retained.compile(&small);
    let mut flip = false;
    let default_full = time(|| {
        flip = !flip;
        let _ = std::hint::black_box(retained.compile(if flip { &large } else { &small }));
    });
    let mut bound = LayerEditor::new(&small).unwrap();
    let consumers = bound.set_state_default("overlay-size", 7).unwrap().edited().len();
    let ctx = ml_style_vm::EvalContext::at_zoom(0.);
    let radius = |editor: &LayerEditor| {
        editor.layer("overlay-point").unwrap().paint(ml_style_vm::style::Paint::CircleRadius).evaluate(&ctx).as_f64()
    };
    assert_eq!(radius(&bound), Some(7.));
    bound.set_state_default("overlay-size", 6).unwrap();
    assert_eq!(radius(&bound), Some(6.));
    let mut flip = false;
    let default_edit = time(|| {
        flip = !flip;
        std::hint::black_box(bound.set_state_default("overlay-size", if flip { 7 } else { 6 }).unwrap());
    });
    println!("layers: {count}");
    println!("thread CPU µs, median of 60");
    println!("fresh StyleCompiler: {fresh:.0}");
    println!("retained, same document: {same:.0}");
    println!("retained, add or remove one overlay layer and source: {toggle:.0}");
    println!("LayerEditor, add or remove one overlay layer and source: {membership:.2}");
    println!("retained, move one layer: {reorder:.0}");
    println!("LayerEditor, move one layer: {move_edit:.2}");
    println!("retained, change one state default on overlay: {default_full:.2}");
    println!("LayerEditor, change one state default on overlay ({consumers} refreshed): {default_edit:.2}");
    println!("serde_json equality of every layer: {compare:.0}");
    println!("LayerEditor, one paint edit on the overlay layer: {edit:.0}");
}
