use super::*;
use crate::EvalContext;
use serde_json::json;

#[cfg(not(target_arch = "wasm32"))]
mod sequences;

fn sample() -> J {
    json!({"version":8,"state":{"show":{"default":"none"}},"layers":[
        {"id":"background","type":"background"},
        {"id":"a","type":"line","source":"s","filter":true},
        {"id":"other","type":"line","source":"t","filter":true},
        {"id":"b","type":"line","source":"s","filter":true},
        {"id":"c","type":"line","source":"s","filter":false,"minzoom":4},
        {"id":"d","type":"line","source":"s","filter":false}
    ]})
}

fn compare(editor: &LayerEditor, doc: &J) {
    let (fresh, errors) = CompiledLayers::compile(doc);
    assert!(errors.is_empty(), "{errors:?}");
    assert_eq!(fresh.len(), editor.layers().len());
    editor.readers.assert_matches(&fresh);
    for (a, b) in editor.layers().iter().zip(&fresh) {
        assert_eq!(a.id(), b.id());
        assert_eq!(a.layout_group_index(), b.layout_group_index(), "layout of {}", a.id());
        assert_eq!(a.layout_zoom_group_index(), b.layout_zoom_group_index(), "zoom of {}", a.id());
        assert_eq!((a.min_zoom(), a.max_zoom()), (b.min_zoom(), b.max_zoom()));
        assert_eq!(a.needs_geometry(), b.needs_geometry(), "needs_geometry of {}", a.id());
        assert_eq!(a.has_uncompiled_inputs(), b.has_uncompiled_inputs(), "uncompiled of {}", a.id());
        for zoom in [0., 1., 4., 6., 12.] {
            let ctx = EvalContext::at_zoom(zoom);
            assert_eq!(a.is_hidden(&ctx), b.is_hidden(&ctx));
            assert_eq!(a.filter().map(|f| f.evaluate(&ctx).to_json()), b.filter().map(|f| f.evaluate(&ctx).to_json()));
            for (name, pa) in a.paint_properties().named_values() {
                let pb = b.paint_properties().get(name).unwrap();
                assert_eq!(
                    pa.evaluate(&ctx).to_json(),
                    pb.evaluate(&ctx).to_json(),
                    "paint {name} of {} at z{zoom}",
                    a.id()
                );
            }
            for (name, la) in a.layout_properties().named_values() {
                let lb = b.layout_properties().get(name).unwrap();
                assert_eq!(
                    la.evaluate(&ctx).to_json(),
                    lb.evaluate(&ctx).to_json(),
                    "layout {name} of {} at z{zoom}",
                    a.id()
                );
            }
        }
    }
}

#[test]
fn default_edits_rebind_only_consumers_and_survive_moves_and_overrides() {
    let mut doc = json!({"version":8,"state":{
        "ink":{"default":"red"},"show":{"default":"visible"},"keep":{"default":true}
    },"layers":[
        {"id":"a","type":"line","source":"s","filter":["global-state","keep"],
            "layout":{"visibility":["global-state","show"]},"paint":{"line-color":["global-state","ink"]}},
        {"id":"b","type":"line","source":"s","paint":{"line-width":2}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let old = editor.clone();
    let changes = editor.set_state_default("ink", "blue").unwrap();
    assert_eq!(changes.changed_defaults(), ["ink"]);
    assert_eq!(changes.edited(), [0]);
    assert!(changes.is_paint_only(0));
    assert!(Arc::ptr_eq(&old.layers()[1].data, &editor.layers()[1].data));
    assert!(Arc::ptr_eq(old.layers()[0].filter().unwrap(), editor.layers()[0].filter().unwrap()));
    compare(&old, &doc);
    doc["state"]["ink"]["default"] = json!("blue");
    compare(&editor, &doc);
    let overrides = crate::GlobalState::from_values(&json!({"ink":"lime"})).unwrap();
    let ctx = EvalContext::at_zoom(0.).with_global_state(overrides);
    let paint = |e: &LayerEditor| e.layers()[0].paint(Paint::LineColor).evaluate(&ctx).to_json();
    assert_eq!(paint(&editor), paint(&old));
    let changed = editor
        .apply_edits([
            LayerEdit::set_state_default("show", "visible"),
            LayerEdit::move_layer("a", None),
            LayerEdit::set_state_default("show", "none"),
            LayerEdit::set_state_default("keep", false),
            LayerEdit::paint("a", Paint::LineWidth, 4),
        ])
        .unwrap();
    assert_eq!(changed.changed_defaults(), ["keep", "show"]);
    assert_eq!(changed.edited(), [1]);
    assert_eq!(changed.filter_edited(), [1]);
    assert_eq!(changed.layout_edited(), [1]);
    assert_eq!(changed.paint_edited(), [1]);
    doc["state"]["keep"]["default"] = json!(false);
    doc["state"]["show"]["default"] = json!("none");
    doc["layers"][0]["paint"]["line-width"] = json!(4);
    doc["layers"].as_array_mut().unwrap().reverse();
    compare(&editor, &doc);
    assert_eq!(editor.set_state_default("ink", "red").unwrap().edited(), [1]);
    doc["state"]["ink"]["default"] = json!("red");
    compare(&editor, &doc);
}

#[test]
fn default_readers_follow_reversed_order_and_removals() {
    let doc = json!({"version":8, "state":{"ink":{"default":"red"}, "other":{"default":"blue"}}, "layers":[
        {"id":"a","type":"background","paint":{"background-color":["global-state","ink"]}},
        {"id":"b","type":"background","paint":{"background-color":["global-state","other"]}},
        {"id":"gone","type":"background","paint":{"background-color":["global-state","ink"]}},
        {"id":"c","type":"background","paint":{"background-color":["global-state","ink"]}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    editor.apply_edits([LayerEdit::remove_layer("gone"), LayerEdit::move_layer("c", Some("a"))]).unwrap();
    assert_eq!(editor.set_state_default("ink", "green").unwrap().edited(), [0, 1]);
    assert_eq!(editor.set_state_default("other", "red").unwrap().edited(), [2]);
}

#[test]
fn sparse_readers_survive_replacement_and_mixed_edits() {
    let color = json!(["global-state", "ink"]);
    let layer = |id: &str| json!({"id":id,"type":"background","paint":{"background-color":color}});
    let doc = json!({"version":8, "state":{"ink":{"default":"red"}}, "layers":[
        layer("a"), {"id":"gap","type":"background"}, layer("b"), layer("c")
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    editor.set_paint_property("a", "background-color", "black").unwrap();
    editor.set_paint_property("c", "background-color", "white").unwrap();
    assert_eq!(editor.set_state_default("ink", "green").unwrap().edited(), [2]);
    editor
        .apply_edits([
            LayerEdit::remove_layer("b"),
            LayerEdit::add_layer(layer("b"), Some("a")),
            LayerEdit::paint("c", "background-color", color.clone()),
            LayerEdit::paint("a", "background-color", color),
        ])
        .unwrap();
    let changes = editor
        .apply_edits([LayerEdit::paint("a", "background-opacity", 0.5), LayerEdit::set_state_default("ink", "blue")])
        .unwrap();
    assert_eq!(changes.edited(), [0, 1, 3]);
    assert_eq!(changes.paint_edited(), [0, 1, 3]);
    editor.set_paint_property("b", "background-color", "white").unwrap();
    assert_eq!(editor.set_state_default("ink", "red").unwrap().edited(), [1, 3]);
}

#[test]
fn default_edits_clear_cached_programs_even_without_current_readers() {
    let mut doc = sample();
    let mut editor = LayerEditor::new(&doc).unwrap();
    let expression = json!(["global-state", "show"]);
    editor.set_layout_property("a", Layout::Visibility, expression.clone()).unwrap();
    editor.set_layout_property("a", Layout::Visibility, "visible").unwrap();
    assert!(editor.cache.is_some());
    let change = editor.set_state_default("show", "visible").unwrap();
    assert_eq!(change.changed_defaults(), ["show"]);
    assert!(change.edited().is_empty());
    assert!(editor.cache.is_none());
    editor.set_layout_property("b", Layout::Visibility, expression.clone()).unwrap();
    doc["layers"][1]["layout"] = json!({"visibility":"visible"});
    doc["layers"][3]["layout"] = json!({"visibility":expression});
    doc["state"]["show"]["default"] = json!("visible");
    compare(&editor, &doc);
    assert!(
        editor
            .apply_edits([LayerEdit::set_state_default("show", "none"), LayerEdit::filter("b", json!(["=="])),])
            .is_err()
    );
    assert_eq!(editor.state_defaults().values().get("show").unwrap().as_str(), Some("visible"));
    compare(&editor, &doc);
}

#[test]
fn declared_null_removal_last_write_and_bounded_literals() {
    let mut editor = LayerEditor::new(&sample()).unwrap();
    let set = editor.set_state_default("k", J::Null).unwrap();
    assert_eq!(set.changed_defaults(), ["k"]);
    assert!(editor.state_defaults().values().contains_key("k"));
    let noop = editor
        .apply_edits([LayerEdit::remove_state_declaration("k"), LayerEdit::set_state_default("k", J::Null)])
        .unwrap();
    assert_eq!(noop, LayerChanges::default());
    assert_eq!(editor.remove_state_declaration("k").unwrap().changed_defaults(), ["k"]);
    assert!(!editor.state_defaults().values().contains_key("k"));
    assert_eq!(editor.remove_state_declaration("k").unwrap(), LayerChanges::default());
    let nested = json!({"a":[1,2]});
    editor.set_state_default("obj", nested.clone()).unwrap();
    assert_eq!(editor.set_state_default("obj", nested).unwrap(), LayerChanges::default());
    let deep = (0..200).fold(J::Null, |v, _| J::Array(vec![v]));
    assert!(
        editor
            .apply_edits([LayerEdit::set_state_default("bad", deep), LayerEdit::remove_state_declaration("obj")])
            .is_err()
    );
    assert!(editor.state_defaults().values().contains_key("obj"));
}

#[test]
fn moving_layers_keeps_programs_and_recomputes_both_leaders() {
    let mut doc = sample();
    let mut editor = LayerEditor::new(&doc).unwrap();
    let old = editor.clone();
    let changes = editor
        .apply_edits([
            LayerEdit::move_layer("b", Some("a")),
            LayerEdit::move_layer("d", Some("c")),
            LayerEdit::move_layer("other", None),
        ])
        .unwrap();
    assert!(changes.order_changed());
    let order = [0, 3, 1, 5, 4, 2];
    assert_eq!(order.map(Some), core::array::from_fn(|i| changes.previous_index(i)));
    assert_eq!(changes.affected(), [1, 2, 3, 4]);
    assert!(changes.edited().is_empty());
    for (i, layer) in editor.layers().iter().enumerate() {
        assert_eq!(editor.layer_index(layer.id()), Some(i));
        let from = changes.previous_index(i).unwrap();
        assert!(Arc::ptr_eq(&layer.data, &old.layers()[from].data));
    }
    compare(&old, &doc);
    let base = doc["layers"].take();
    doc["layers"] = J::Array(order.iter().map(|&i| base[i].clone()).collect());
    compare(&editor, &doc);
    // A later split must find the relocated members, including the old leader.
    editor.set_filter("b", false).unwrap();
    doc["layers"][1]["filter"] = json!(false);
    compare(&editor, &doc);
}

#[test]
fn moves_are_atomic_and_report_property_changes_at_final_positions() {
    let mut editor = LayerEditor::new(&sample()).unwrap();
    let mut doc = sample();
    for invalid in [
        LayerEdit::move_layer("missing", None),
        LayerEdit::move_layer("d", Some("missing")),
        LayerEdit::paint("a", "not-a-property", 1),
        LayerEdit::filter("b", json!(["=="])),
    ] {
        assert!(
            editor
                .apply_edits([LayerEdit::move_layer("d", Some("a")), LayerEdit::filter("a", false), invalid])
                .is_err()
        );
        compare(&editor, &doc);
        assert_eq!(editor.layer_index("a"), Some(1));
    }
    let unchanged = editor
        .apply_edits([
            LayerEdit::move_layer("d", Some("d")),
            LayerEdit::move_layer("b", None),
            LayerEdit::move_layer("b", Some("c")),
        ])
        .unwrap();
    assert_eq!(unchanged, LayerChanges::default());
    let delta = editor
        .apply_edits([
            LayerEdit::paint("a", "line-width", 3),
            LayerEdit::move_layer("d", Some("a")),
            LayerEdit::filter("d", true),
        ])
        .unwrap();
    assert_eq!(delta.edited(), [1, 2]);
    assert_eq!(delta.filter_edited(), [1]);
    assert_eq!(delta.paint_edited(), [2]);
    let layers = doc["layers"].as_array_mut().unwrap();
    let last = layers.pop().unwrap();
    layers.insert(1, last);
    layers[1]["filter"] = json!(true);
    layers[2]["paint"] = json!({"line-width":3});
    compare(&editor, &doc);
}

#[test]
fn every_single_move_matches_fresh_groups() {
    let doc = sample();
    let base = LayerEditor::new(&doc).unwrap();
    for from in 0..base.layers().len() {
        for to in 0..=base.layers().len() {
            let mut editor = base.clone();
            let id = base.layers()[from].id();
            let anchor = base.layers().get(to).map(|layer| layer.id());
            let mut expected = doc.clone();
            let layers = expected["layers"].as_array_mut().unwrap();
            let moved = layers.remove(from);
            layers.insert(to - usize::from(from < to), moved);
            let delta = editor.move_layer(id, anchor).unwrap();
            assert_eq!(delta.order_changed(), doc != expected);
            compare(&editor, &expected);
        }
    }
}

#[test]
fn simultaneous_splits_merges_and_repeated_writes_match_fresh_programs() {
    let mut doc = sample();
    let mut editor = LayerEditor::new(&doc).unwrap();
    let before = editor.clone();
    let changes = editor
        .apply_edits([
            LayerEdit::Filter { id: "d", filter: json!(true) },
            LayerEdit::Filter { id: "a", filter: json!(["==", "type", "road"]) },
            LayerEdit::ZoomRange { id: "a", min: Some(4.), max: None },
            LayerEdit::Filter { id: "a", filter: json!(false) },
            LayerEdit::Layout { id: "other", property: "visibility", value: json!(["global-state", "show"]) },
        ])
        .unwrap();
    assert_eq!(changes.edited(), [1, 2, 5]);
    assert_eq!(changes.affected(), [1, 2, 3, 4, 5]);
    assert_eq!(editor.cache.as_ref().unwrap().cached_expressions(), 3);
    for i in [0, 3, 4] {
        assert!(Arc::ptr_eq(&before.layers()[i].data, &editor.layers()[i].data));
    }
    compare(&before, &doc);
    doc["layers"][1]["filter"] = json!(false);
    doc["layers"][1]["minzoom"] = json!(4.0);
    doc["layers"][2]["layout"] = json!({"visibility":["global-state","show"]});
    doc["layers"][5]["filter"] = json!(true);
    compare(&editor, &doc);
    assert!(editor.layers()[2].is_hidden(&EvalContext::at_zoom(6.)));
    for _ in 0..3 {
        editor
            .apply_edits([
                LayerEdit::ZoomRange { id: "a", min: None, max: None },
                LayerEdit::Filter { id: "a", filter: json!(true) },
                LayerEdit::Filter { id: "d", filter: json!(false) },
                LayerEdit::Layout { id: "other", property: "visibility", value: J::Null },
            ])
            .unwrap();
        compare(&editor, &sample());
    }
}

#[test]
fn rejection_keeps_all_layers_groups_and_cache_and_reports_document_indices() {
    let mut editor = LayerEditor::new(&sample()).unwrap();
    editor.apply_edits([LayerEdit::Filter { id: "b", filter: json!(["==", "kind", "road"]) }]).unwrap();
    let before = editor.clone();
    for bad in [
        LayerEdit::Layout { id: "d", property: "visibility", value: json!("invalid") },
        LayerEdit::Layout { id: "d", property: "circle-radius", value: J::Null },
        LayerEdit::Filter { id: "d", filter: json!(["=="]) },
        LayerEdit::Filter { id: "d", filter: json!(["==", ["feature-state", "x"], 1]) },
        LayerEdit::ZoomRange { id: "d", min: Some(f64::NAN), max: None },
        LayerEdit::ZoomRange { id: "d", min: None, max: Some(25.) },
    ] {
        let errors = editor.apply_edits([LayerEdit::Filter { id: "a", filter: json!(false) }, bad]).unwrap_err();
        assert!(errors.iter().all(|e| e.path.starts_with("layers[5].")), "{errors:?}");
        assert_eq!(before.members, editor.members);
        assert!(Arc::ptr_eq(before.cache.as_ref().unwrap(), editor.cache.as_ref().unwrap()));
        for (a, b) in before.layers().iter().zip(editor.layers()) {
            assert!(Arc::ptr_eq(&a.data, &b.data));
        }
    }
    assert!(
        editor
            .apply_edits([
                LayerEdit::Filter { id: "a", filter: json!(false) },
                LayerEdit::Filter { id: "absent", filter: J::Null }
            ])
            .is_err()
    );
    editor.apply_edits([LayerEdit::Filter { id: "b", filter: json!(true) }]).unwrap();
    compare(&editor, &sample());
}

#[test]
fn empty_and_cancelled_batches_do_not_clear_reuse() {
    let mut editor = LayerEditor::new(&sample()).unwrap();
    assert_eq!(editor.apply_edits([]).unwrap(), LayerChanges::default());
    let cancel = [
        LayerEdit::Filter { id: "a", filter: json!(false) },
        LayerEdit::Filter { id: "a", filter: json!(true) },
        LayerEdit::Layout { id: "a", property: "visibility", value: json!("none") },
        LayerEdit::Layout { id: "a", property: "visibility", value: J::Null },
    ];
    assert_eq!(editor.apply_edits(cancel).unwrap(), LayerChanges::default());
    assert!(editor.cache.is_none());
    editor.apply_edits([LayerEdit::ZoomRange { id: "b", min: Some(1.), max: None }]).unwrap();
    let filter = editor.layers()[3].filter().unwrap().clone();
    editor.apply_edits([LayerEdit::ZoomRange { id: "b", min: None, max: None }]).unwrap();
    assert!(Arc::ptr_eq(&filter, editor.layers()[3].filter().unwrap()));
}

#[test]
fn cancelled_edits_do_not_expand_a_paint_only_change() {
    let mut editor = LayerEditor::new(&sample()).unwrap();
    let peer = editor.layers()[3].clone();
    let changes = editor
        .apply_edits([
            LayerEdit::filter("a", false),
            LayerEdit::zoom_range("b", Some(3.), Some(10.)),
            LayerEdit::paint("a", Paint::LineWidth, 4),
            LayerEdit::filter("a", true),
            LayerEdit::zoom_range("b", None, None),
        ])
        .unwrap();
    assert_eq!(
        changes,
        LayerChanges {
            edited: vec![1],
            affected: vec![1],
            paint_edited: vec![1],
            paint_properties: vec![(1, "line-width".into())],
            ..Default::default()
        }
    );
    assert!(Arc::ptr_eq(&editor.layers()[3].data, &peer.data));
    let mut doc = sample();
    doc["layers"][1]["paint"] = json!({"line-width": 4});
    compare(&editor, &doc);
}

#[test]
fn edit_and_document_checks_report_the_same_zoom_and_raster_errors() {
    let doc = json!({"version":8, "sources":{"s":{"type":"raster","tiles":["https://example.org/{z}/{x}/{y}"]}},
        "layers":[{"id":"r","type":"raster","source":"s","paint":{"raster-resampling":"nearest"}}]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let original = editor.layers()[0].clone();
    for (edit, key, value, path) in [
        (LayerEdit::zoom_range("r", Some(-1.), None), "minzoom", json!(-1), "layers[0].minzoom"),
        (LayerEdit::zoom_range("r", None, Some(25.)), "maxzoom", json!(25), "layers[0].maxzoom"),
        (
            LayerEdit::paint("r", "resampling", "linear"),
            "paint",
            json!({"raster-resampling":"nearest","resampling":"linear"}),
            "layers[0].paint",
        ),
    ] {
        let mut invalid = doc.clone();
        invalid["layers"][0][key] = value;
        let diagnostics = crate::style::validate(&invalid);
        let expected = diagnostics.iter().find(|d| d.path == path).unwrap();
        let errors = editor.apply_edits([edit]).unwrap_err();
        assert!(errors.iter().any(|e| e == expected), "{errors:?}");
        assert!(Arc::ptr_eq(&original.data, &editor.layers()[0].data));
    }
    // An unrelated edit can still be made to a leniently compiled raster.
    let mut invalid = doc;
    invalid["layers"][0]["paint"]["resampling"] = json!("linear");
    let mut editor = LayerEditor::new(&invalid).unwrap();
    editor.set_paint_property("r", "raster-opacity", 0.5).unwrap();
    editor.set_zoom_range("r", Some(0.), Some(24.)).unwrap();
    editor.set_zoom_range("r", None, None).unwrap();
    assert!(editor.set_zoom_range("r", Some(f64::NAN), None).is_err());
}

#[test]
fn references_are_frozen_before_a_batch_including_forward_references() {
    let mut doc = json!({"layers":[
        {"id":"child","ref":"parent"},
        {"id":"parent","type":"line","source":"s","filter":true}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    editor
        .apply_edits([
            LayerEdit::Filter { id: "parent", filter: json!(false) },
            LayerEdit::ZoomRange { id: "child", min: Some(4.), max: None },
        ])
        .unwrap();
    doc["layers"][0] = json!({"id":"child","type":"line","source":"s","filter":true,"minzoom":4.});
    doc["layers"][1]["filter"] = json!(false);
    compare(&editor, &doc);
    doc["layers"][0] = json!({"id":"child","ref":"missing"});
    assert!(LayerEditor::new(&doc).is_err());
    doc["layers"][0] = doc["layers"][1].clone();
    assert!(LayerEditor::new(&doc).is_err());
}

#[test]
fn grouping_checks_exact_syntax_even_when_fingerprints_match() {
    let mut doc = json!({"layers":[
        {"id":"a","type":"line","source":"s","layout":{"line-sort-key":0.0,"visibility":"visible"}},
        {"id":"b","type":"line","source":"s","layout":{"visibility":"visible","line-sort-key":0.0}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    for n in [-0.0_f64, 0.0, -0.0] {
        editor.apply_edits([LayerEdit::Layout { id: "a", property: "line-sort-key", value: json!(n) }]).unwrap();
        doc["layers"][0]["layout"]["line-sort-key"] = json!(n);
        compare(&editor, &doc);
        assert_eq!(editor.layers()[1].layout_group_index(), usize::from(n.is_sign_negative()));
    }
}

#[test]
fn clearing_last_layout_property_remerges_group_and_reuses_paint_programs() {
    let doc = json!({"layers":[
        {"id":"a","type":"line","source":"s","paint":{"line-width":["+",1,["number",["get","w"],4]]}},
        {"id":"b","type":"line","source":"s","paint":{"line-width":["+",2,["number",["get","w"],4]]}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let paint_a = editor.layers()[0].paint("line-width").as_expression().unwrap().clone();
    let paint_b = editor.layers()[1].paint("line-width").as_expression().unwrap().clone();
    assert_eq!(editor.layers()[0].layout_group_index(), editor.layers()[1].layout_group_index());
    editor.apply_edits([LayerEdit::Layout { id: "a", property: "visibility", value: json!("none") }]).unwrap();
    assert_ne!(editor.layers()[0].layout_group_index(), editor.layers()[1].layout_group_index());
    editor.apply_edits([LayerEdit::Layout { id: "b", property: "visibility", value: json!("none") }]).unwrap();
    editor.apply_edits([LayerEdit::Layout { id: "a", property: "visibility", value: J::Null }]).unwrap();
    editor.apply_edits([LayerEdit::Layout { id: "b", property: "visibility", value: J::Null }]).unwrap();
    assert_eq!(editor.layers()[0].layout_group_index(), editor.layers()[1].layout_group_index());
    compare(&editor, &doc);
    // Paint programs are reused without recompilation even when alternating layers.
    assert!(Arc::ptr_eq(
        editor.layers()[0].paint("line-width").as_expression().unwrap().compiled.as_ref().unwrap(),
        paint_a.compiled.as_ref().unwrap(),
    ));
    assert!(Arc::ptr_eq(
        editor.layers()[1].paint("line-width").as_expression().unwrap().compiled.as_ref().unwrap(),
        paint_b.compiled.as_ref().unwrap(),
    ));
    assert_eq!(editor.layers()[0].paint("line-width").evaluate(&EvalContext::default()).as_f64(), Some(5.));
    assert_eq!(editor.layers()[1].paint("line-width").evaluate(&EvalContext::default()).as_f64(), Some(6.));
}

#[test]
fn unrelated_lenient_fallbacks_do_not_block_valid_edits() {
    let doc = json!({"layers":[
        {"id":"a","type":"line","source":"s","filter":["=="],"layout":{"line-cap":123,"unknown-prop":true},
         "paint":{"line-width":"bad"}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    assert!(editor.layers()[0].has_uncompiled_inputs());
    // Editing zoom or visibility succeeds despite the pre-existing invalid filter and line-cap.
    editor
        .apply_edits([
            LayerEdit::ZoomRange { id: "a", min: Some(2.), max: Some(10.) },
            LayerEdit::Layout { id: "a", property: "visibility", value: json!("none") },
        ])
        .unwrap();
    assert_eq!((editor.layers()[0].min_zoom(), editor.layers()[0].max_zoom()), (2., 10.));
    assert!(editor.layers()[0].is_hidden(&EvalContext::at_zoom(5.)));
    assert!(editor.layers()[0].has_uncompiled_inputs());
    // Fixing filter works, while writing an invalid value to a touched field is still rejected.
    editor.apply_edits([LayerEdit::Filter { id: "a", filter: json!(true) }]).unwrap();
    assert!(editor.apply_edits([LayerEdit::Layout { id: "a", property: "line-cap", value: json!(99) }]).is_err());
}

#[test]
fn edit_diagnostics_match_fresh_compilation_for_the_touched_property() {
    let mut doc = json!({"layers":[
        {"id":"a","type":"line","source":"s","paint":{"line-color":["=="]}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let bad = json!(["+", 1, "bad"]);
    doc["layers"][0]["paint"]["line-width"] = bad.clone();
    let (_, diagnostics) = CompiledLayers::compile(&doc);
    let expected: Vec<_> = diagnostics.iter().filter(|d| d.path == r#"layers[0].paint["line-width"][2]"#).collect();
    assert_eq!(expected.len(), 1, "{diagnostics:?}");
    let errors = editor.apply_edits([LayerEdit::Paint { id: "a", property: "line-width", value: bad }]).unwrap_err();
    let actual: Vec<_> = errors.iter().filter(|d| d.code == DiagnosticCode::Compilation).collect();
    assert_eq!(actual, expected);
    editor.apply_edits([LayerEdit::Paint { id: "a", property: "line-width", value: json!(2) }]).unwrap();
    assert!(editor.layers()[0].has_uncompiled_inputs());
    editor.apply_edits([LayerEdit::Paint { id: "a", property: "line-color", value: J::Null }]).unwrap();
    assert!(!editor.layers()[0].has_uncompiled_inputs());
}

#[test]
fn constructor_and_staging_reject_malformed_and_overdepth_inputs() {
    assert!(LayerEditor::new(&json!({})).is_err());
    assert!(LayerEditor::new(&json!({"layers":[{}]})).is_err());
    assert!(LayerEditor::new(&json!({"layers":[{"id":"a"}]})).is_err());
    let mut deep = J::Null;
    for _ in 0..140 {
        deep = json!([deep]);
    }
    assert!(LayerEditor::new(&json!({"layers":[{"id":"a","type":"line","metadata":deep}]})).is_err());
    assert!(
        LayerEditor::new(&json!({"layers":[
            {"id":"p","type":"line","metadata":deep},
            {"id":"c","ref":"p"}
        ]}))
        .is_err()
    );
    let mut bad_layout = LayerEditor::new(&json!({"layers":[{"id":"a","type":"line","layout":123}]})).unwrap();
    assert!(
        bad_layout.apply_edits([LayerEdit::Layout { id: "a", property: "visibility", value: json!("none") }]).is_err()
    );
    let mut bad_paint = LayerEditor::new(&json!({"layers":[{"id":"a","type":"line","paint":123}]})).unwrap();
    assert!(bad_paint.apply_edits([LayerEdit::Paint { id: "a", property: "line-width", value: json!(2) }]).is_err());
}

#[test]
fn paint_only_edit_preserves_layout_groups_and_peer_layers() {
    let mut doc = sample();
    let mut editor = LayerEditor::new(&doc).unwrap();
    let before = editor.clone();
    let filter_a = before.layers()[1].filter().unwrap().clone();

    let changes = editor
        .apply_edits([
            LayerEdit::Paint {
                id: "a",
                property: "line-width",
                value: json!(["interpolate", ["linear"], ["zoom"], 0, 1, 10, 8]),
            },
            LayerEdit::Paint { id: "a", property: "line-color", value: json!("#ff0000") },
        ])
        .unwrap();
    assert_eq!(changes.edited(), [1]);
    assert_eq!(changes.affected(), [1]);
    assert_eq!(editor.layers()[1].layout_group_index(), before.layers()[1].layout_group_index());
    assert_eq!(editor.layers()[1].layout_zoom_group_index(), before.layers()[1].layout_zoom_group_index());
    assert!(Arc::ptr_eq(&before.layers()[3].data, &editor.layers()[3].data));
    assert!(Arc::ptr_eq(&filter_a, editor.layers()[1].filter().unwrap()));

    doc["layers"][1]["paint"] =
        json!({"line-width": ["interpolate", ["linear"], ["zoom"], 0, 1, 10, 8], "line-color": "#ff0000"});
    compare(&editor, &doc);

    // Clearing all paint properties restores defaults and drops the empty paint object.
    let changes = editor
        .apply_edits([
            LayerEdit::Paint { id: "a", property: "line-width", value: J::Null },
            LayerEdit::Paint { id: "a", property: "line-color", value: J::Null },
        ])
        .unwrap();
    assert_eq!(changes.edited(), [1]);
    assert_eq!(changes.affected(), [1]);
    compare(&editor, &sample());

    // Cancelling paint edits is a no-op.
    let cancel = editor
        .apply_edits([
            LayerEdit::Paint { id: "a", property: "line-width", value: json!(5) },
            LayerEdit::Paint { id: "a", property: "line-width", value: J::Null },
        ])
        .unwrap();
    assert_eq!(cancel, LayerChanges::default());
}

#[test]
fn paint_edit_combined_with_peer_layout_edit_regroups_correctly() {
    let mut doc = sample();
    let mut editor = LayerEditor::new(&doc).unwrap();
    let changes = editor
        .apply_edits([
            LayerEdit::Paint { id: "a", property: "line-width", value: json!(6) },
            LayerEdit::Layout { id: "b", property: "visibility", value: json!("none") },
        ])
        .unwrap();
    assert_eq!(changes.edited(), [1, 3]);
    assert_eq!(changes.affected(), [1, 3]);
    doc["layers"][1]["paint"] = json!({"line-width": 6});
    doc["layers"][3]["layout"] = json!({"visibility": "none"});
    compare(&editor, &doc);
}

#[test]
fn paint_transitions_and_validation_reject_atomically() {
    let mut editor = LayerEditor::new(&sample()).unwrap();

    editor
        .apply_edits([LayerEdit::Paint {
            id: "a",
            property: "line-width-transition",
            value: json!({"duration": 300, "delay": 50}),
        }])
        .unwrap();
    editor.apply_edits([LayerEdit::Paint { id: "a", property: "line-width-transition", value: J::Null }]).unwrap();
    compare(&editor, &sample());

    let before = editor.clone();
    for bad in [
        LayerEdit::Paint { id: "d", property: "fill-color", value: json!("#000") },
        LayerEdit::Paint { id: "d", property: "unknown-transition", value: json!({"duration": 100}) },
        LayerEdit::Paint { id: "d", property: "line-width-transition", value: json!({"duration": -1}) },
        LayerEdit::Paint { id: "d", property: "line-width", value: json!("wide") },
        LayerEdit::Paint { id: "d", property: "line-width", value: json!(-1) },
        LayerEdit::Paint { id: "d", property: "line-width", value: json!(["=="]) },
    ] {
        let errors = editor
            .apply_edits([LayerEdit::Paint { id: "a", property: "line-width", value: json!(4) }, bad])
            .unwrap_err();
        assert!(errors.iter().all(|e| e.path.starts_with("layers[5].")), "{errors:?}");
        for (a, b) in before.layers().iter().zip(editor.layers()) {
            assert!(Arc::ptr_eq(&a.data, &b.data));
        }
    }

    let mut raster = LayerEditor::new(&json!({"layers":[
        {"id":"r","type":"raster","source":"s","paint":{"raster-resampling":"nearest"}}
    ]}))
    .unwrap();
    assert!(
        raster.apply_edits([LayerEdit::Paint { id: "r", property: "resampling", value: json!("linear") }]).is_err()
    );
}

#[test]
fn paint_edit_updates_needs_geometry_and_uncompiled_inputs() {
    let doc = json!({"layers":[
        {"id":"a","type":"line","source":"s","paint":{"line-width":["=="]}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    assert!(editor.layers()[0].has_uncompiled_inputs());
    assert!(!editor.layers()[0].needs_geometry());

    // Unrelated valid paint edit succeeds while pre-existing bad paint stays uncompiled.
    editor.apply_edits([LayerEdit::Paint { id: "a", property: "line-color", value: json!("#00ff00") }]).unwrap();
    assert!(editor.layers()[0].has_uncompiled_inputs());

    // Fixing the bad paint property clears has_uncompiled_inputs.
    editor.apply_edits([LayerEdit::Paint { id: "a", property: "line-width", value: json!(3) }]).unwrap();
    assert!(!editor.layers()[0].has_uncompiled_inputs());

    // Adding and removing a geometry-dependent paint expression updates needs_geometry.
    editor
        .apply_edits([LayerEdit::Paint {
            id: "a",
            property: "line-width",
            value: json!(["case", ["<", ["distance", {"type": "Point", "coordinates": [0, 0]}], 10], 4, 1]),
        }])
        .unwrap();
    assert!(editor.layers()[0].needs_geometry());

    editor.apply_edits([LayerEdit::Paint { id: "a", property: "line-width", value: J::Null }]).unwrap();
    assert!(!editor.layers()[0].needs_geometry());
}

#[test]
fn single_edits_accept_typed_keys_and_json_names_and_preserve_the_revision_on_error() {
    let mut doc = sample();
    let mut editor = LayerEditor::new(&doc).unwrap();
    let paint = editor.set_paint_property("a", Paint::LineWidth, json!(5)).unwrap();
    assert!(paint.is_paint_only(1));
    assert_eq!(paint.affected(), [1]);
    assert_eq!(editor.set_paint_property("a", "line-width", json!(5)).unwrap(), LayerChanges::default());
    assert_eq!(editor.set_layout_property("a", Layout::Visibility, json!("none")).unwrap().layout_edited(), [1]);
    assert_eq!(editor.set_filter("a", json!(false)).unwrap().filter_edited(), [1]);
    assert_eq!(editor.set_zoom_range("a", Some(2.), Some(8.)).unwrap().zoom_edited(), [1]);

    doc["layers"][1]["paint"] = json!({"line-width":5});
    doc["layers"][1]["layout"] = json!({"visibility":"none"});
    doc["layers"][1]["filter"] = json!(false);
    doc["layers"][1]["minzoom"] = json!(2.);
    doc["layers"][1]["maxzoom"] = json!(8.);
    assert!(editor.set_paint_property("a", Paint::FillColor, json!("red")).is_err());
    assert!(editor.set_layout_property("a", "visibility", json!("invalid")).is_err());
    assert!(editor.set_filter("missing", J::Null).is_err());
    assert!(editor.set_zoom_range("a", Some(-1.), None).is_err());
    compare(&editor, &doc);

    editor.set_paint_property("a", "line-width", J::Null).unwrap();
    editor.set_layout_property("a", "visibility", J::Null).unwrap();
    editor.set_filter("a", J::Null).unwrap();
    editor.set_zoom_range("a", None, None).unwrap();
    let mut cleared = sample();
    cleared["layers"][1].as_object_mut().unwrap().shift_remove("filter");
    compare(&editor, &cleared);
}

#[test]
fn changes_report_edit_categories_and_lookup_helpers() {
    let mut editor = LayerEditor::new(&sample()).unwrap();
    assert_eq!(editor.layer_index("a"), Some(1));
    assert_eq!(editor.layer_index("missing"), None);
    assert_eq!(editor.layer("a").map(Layer::id), Some("a"));
    assert!(editor.layer("missing").is_none());

    // Paint-only edit, even paired with a cancelled layout edit, stays paint-only.
    let changes = editor
        .apply_edits([
            LayerEdit::Layout { id: "a", property: "visibility", value: json!("none") },
            LayerEdit::Layout { id: "a", property: "visibility", value: J::Null },
            LayerEdit::Paint { id: "a", property: "line-width", value: json!(5) },
        ])
        .unwrap();
    assert_eq!(changes.edited(), [1]);
    assert_eq!(changes.affected(), [1]);
    assert!(changes.filter_edited().is_empty());
    assert!(changes.layout_edited().is_empty());
    assert_eq!(changes.paint_edited(), [1]);
    assert!(changes.zoom_edited().is_empty());
    assert!(changes.is_paint_only(1));
    assert!(!changes.is_paint_only(0));

    // Mixed batch classifies each kind independently.
    let mixed = editor
        .apply_edits([
            LayerEdit::Filter { id: "a", filter: json!(["==", "class", "road"]) },
            LayerEdit::Layout { id: "other", property: "visibility", value: json!("none") },
            LayerEdit::Paint { id: "b", property: "line-color", value: json!("#00ff00") },
            LayerEdit::ZoomRange { id: "d", min: Some(2.), max: Some(12.) },
        ])
        .unwrap();
    assert_eq!(mixed.filter_edited(), [1]);
    assert_eq!(mixed.layout_edited(), [2]);
    assert_eq!(mixed.paint_edited(), [3]);
    assert_eq!(mixed.zoom_edited(), [5]);
    assert!(!mixed.is_paint_only(1));
    assert!(!mixed.is_paint_only(2));
    assert!(mixed.is_paint_only(3));
    assert!(!mixed.is_paint_only(5));
}

#[test]
fn parse_lenient_with_editor_shares_layers_and_falls_back_on_uneditable_styles() {
    let inline = json!({
        "version": 8,
        "sources": {"s": {"type": "geojson", "data": {"type": "FeatureCollection", "features": []}}},
        "layers": [
            {"id": "a", "type": "line", "source": "s", "filter": ["==", "kind", "road"]},
            {"id": "b", "ref": "a", "paint": {"line-color": "red"}}
        ]
    });
    // Also accepts borrowed JSON via StyleInput without consuming the caller's value.
    let (style, editor) = crate::style::Style::parse_lenient_with_editor(&inline);
    assert_eq!(style.layers().len(), 2);
    assert!(editor.is_some());
    let (style, editor) = crate::style::Style::parse_lenient_with_editor(inline);
    let mut editor = editor.expect("editable style returns LayerEditor");
    assert_eq!(style.layers().len(), 2);
    assert!(Arc::ptr_eq(&style.layers()[0].data, &editor.layers()[0].data));
    assert!(Arc::ptr_eq(&style.layers()[1].data, &editor.layers()[1].data));
    assert_eq!(style.sources().len(), 1);
    let changes = editor.apply_edits([LayerEdit::Paint { id: "b", property: "line-width", value: json!(3) }]).unwrap();
    assert!(changes.is_paint_only(1));

    // Duplicate IDs cannot be edited, but still produce a lenient Style.
    let dup = json!({"layers": [
        {"id": "dup", "type": "background"},
        {"id": "dup", "type": "background"}
    ]});
    let (style, editor) = crate::style::Style::parse_lenient_with_editor(dup);
    assert!(editor.is_none());
    assert_eq!(style.layers().len(), 2);
}

#[test]
fn filter_groups_for_layers_rebuilds_only_touched_source_layers() {
    let mut editor = LayerEditor::new(&sample()).unwrap();
    let changes = editor
        .apply_edits([
            LayerEdit::Filter { id: "a", filter: json!(["==", "class", "road"]) },
            LayerEdit::Filter { id: "d", filter: J::Null },
        ])
        .unwrap();
    let updated = editor.layers().filter_groups_for_layers(changes.edited());
    // Only source "s" layers (indices 1, 3, 4, 5) are rebuilt; background (0) and source "t" (2) are untouched.
    let indices: Vec<_> = updated.iter().map(|(i, _)| *i).collect();
    assert_eq!(indices, [1, 3, 4, 5]);
    assert!(updated[0].1.is_some()); // a (index 1) keeps filter batching
    assert!(updated[1].1.is_some()); // b (index 3)
    assert!(updated[2].1.is_some()); // c (index 4)
    assert!(updated[3].1.is_none()); // d (index 5) removed its filter

    let full = editor.layers().filter_groups();
    let road =
        crate::Properties::Object(Arc::new([("class".into(), crate::Value::from("road"))].into_iter().collect()));
    let env = crate::Environment::at_zoom(6.);
    let group_a = updated[0].1.as_ref().unwrap();
    let full_a = full[1].as_ref().unwrap();
    assert_eq!(group_a.index(), full_a.index());
    let m_partial = group_a.evaluate_many(&env, core::slice::from_ref(&road), |p| (p, crate::GeometryType::LineString));
    let m_full = full_a.evaluate_many(&env, core::slice::from_ref(&road), |p| (p, crate::GeometryType::LineString));
    assert_eq!(m_partial.features_for(group_a), m_full.features_for(full_a));
    assert_eq!(m_partial.features_for(group_a), [0]);
}

#[test]
fn typed_keys_literal_values_and_layer_lookup_ergonomics() {
    use super::{Layout, Paint};
    let doc = json!({"layers":[
        {"id":"roads","type":"line","source":"s","paint":{"line-color":"black","line-width":1}},
        {"id":"roads-casing","type":"line","source":"s","paint":{"line-color":"gray","line-width":2}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    assert_eq!(editor.layer_index("roads"), Some(0));
    assert_eq!(editor.layer_index("roads-casing"), Some(1));
    assert_eq!(editor.layer_index("missing"), None);
    assert_eq!(editor.layer("roads").map(|l| l.id()), Some("roads"));
    assert!(editor.layer("missing").is_none());

    // Paint-only edit on a shared layout group does not include the unedited peer in `affected`.
    assert_eq!(
        editor.layer("roads").unwrap().layout_group_index(),
        editor.layer("roads-casing").unwrap().layout_group_index()
    );
    let changes = editor.set_paint_property("roads", Paint::LineColor, "red").unwrap();
    assert_eq!(changes.edited(), [0]);
    assert_eq!(changes.affected(), [0]);

    editor.set_paint_property("roads", "line-width", 3.0).unwrap();
    editor
        .set_paint_property("roads", Paint::LineWidth, json!(["interpolate", ["linear"], ["zoom"], 10, 1, 16, 8]))
        .unwrap();
    let batch = editor
        .apply_edits([
            LayerEdit::layout("roads", Layout::Visibility, "none"),
            LayerEdit::filter("roads", json!(["==", ["get", "class"], "primary"])),
            LayerEdit::zoom_range("roads", Some(8.0), None),
        ])
        .unwrap();
    // Filter/layout/zoom edits report both old/new layout-group peers in `affected`.
    assert_eq!(batch.edited(), [0]);
    assert_eq!(batch.affected(), [0, 1]);
    assert_eq!(editor.layer("roads").unwrap().min_zoom(), 8.0);

    editor.set_layout_property("roads", Layout::Visibility, J::Null).unwrap();
    editor.set_filter("roads", J::Null).unwrap();
    editor.set_zoom_range("roads", None, None).unwrap();
    assert_eq!(editor.layer("roads").unwrap().min_zoom(), f64::NEG_INFINITY);
}

fn add_geojson(id: &str, line_metrics: bool) -> LayerEdit<'_> {
    let source = Source::parse(id, json!({"type":"geojson","data":"points.json","lineMetrics":line_metrics})).unwrap();
    LayerEdit::add_source(id, &source).unwrap()
}

#[test]
fn order_changed_compares_final_layer_identities() {
    let mut editor = LayerEditor::new(&json!({"layers":[
        {"id":"a","type":"background"},{"id":"b","type":"background"}
    ]}))
    .unwrap();
    let changes = editor
        .apply_edits([
            LayerEdit::move_layer("a", None),
            LayerEdit::move_layer("a", Some("b")),
            LayerEdit::paint("a", "background-color", "green"),
        ])
        .unwrap();
    assert!(!changes.order_changed());
    assert_eq!(changes.previous_index(0), Some(0));
    let changes = editor
        .apply_edits([
            LayerEdit::remove_layer("a"),
            LayerEdit::add_layer(json!({"id":"a","type":"background"}), Some("b")),
        ])
        .unwrap();
    assert!(changes.order_changed());
    assert_eq!(changes.previous_index(0), None);
    assert_eq!(changes.previous_index(1), Some(1));

    editor.remove_layer("a").unwrap();
    let changes = editor.remove_layer("b").unwrap();
    assert_eq!(changes.removed(), [0]);
    assert!(changes.inserted().is_empty());
    assert!(changes.order_changed());
}

#[test]
fn paint_transition_edits_update_clear_preserve_and_validate_atomically() {
    use super::{Layout, Paint};
    use crate::style::{PaintTransition, Transition};
    let doc = json!({
        "version": 8,
        "sources": {"s": {"type": "vector", "url": "local://tiles"}},
        "layers": [{
            "id": "roads",
            "type": "line",
            "source": "s",
            "source-layer": "road",
            "paint": {
                "line-color": "#000",
                "line-color-transition": {"duration": 400}
            }
        }]
    });
    let mut editor = LayerEditor::new(&doc).unwrap();
    assert_eq!(
        editor.layer("roads").unwrap().paint_transition(Paint::LineColor),
        Some(PaintTransition { duration: Some(400.0), delay: None })
    );

    // Unrelated layout and paint edits preserve existing transitions.
    editor.set_layout_property("roads", Layout::Visibility, "none").unwrap();
    editor.set_paint_property("roads", Paint::LineColor, "#f00").unwrap();
    assert_eq!(
        editor.layer("roads").unwrap().paint_transition(Paint::LineColor),
        Some(PaintTransition { duration: Some(400.0), delay: None })
    );

    // Updating and adding a paint transition.
    editor
        .apply_edits([
            LayerEdit::paint("roads", "line-color-transition", json!({"duration": 600, "delay": 50})),
            LayerEdit::paint("roads", "line-width-transition", json!({"delay": 100})),
        ])
        .unwrap();
    let layer = editor.layer("roads").unwrap();
    assert_eq!(
        layer.paint_transition(Paint::LineColor).unwrap().resolve(None),
        Transition { duration: 600.0, delay: 50.0 }
    );
    assert_eq!(layer.paint_transition(Paint::LineWidth), Some(PaintTransition { duration: None, delay: Some(100.0) }));

    // Invalid transition rejects atomically without mutating state.
    assert!(editor.set_paint_property("roads", "line-color-transition", json!({"duration": -5})).is_err());
    assert_eq!(
        editor.layer("roads").unwrap().paint_transition(Paint::LineColor),
        Some(PaintTransition { duration: Some(600.0), delay: Some(50.0) })
    );

    // Null removes the transition override.
    editor.set_paint_property("roads", "line-color-transition", J::Null).unwrap();
    assert_eq!(editor.layer("roads").unwrap().paint_transition(Paint::LineColor), None);
    assert_eq!(editor.layer("roads").unwrap().paint_transitions().len(), 1);
}

#[test]
fn membership_uses_final_sources_and_defaults_and_tracks_replacements() {
    let mut doc = json!({"version":8,"sources":{},"layers":[{"id":"base","type":"background"}]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let old = editor.clone();
    let dot = json!({"id":"dot","type":"circle","source":"local",
        "paint":{"circle-radius":["global-state","size"]}});
    let delta = editor
        .apply_edits([
            LayerEdit::add_layer(dot.clone(), Some("base")),
            LayerEdit::add_layer(json!({"id":"gone","type":"background"}), Some("dot")),
            LayerEdit::paint("dot", "circle-color", "red"),
            LayerEdit::remove_layer("gone"),
            add_geojson("local", false),
            LayerEdit::set_state_default("size", 9),
        ])
        .unwrap();
    assert!(delta.order_changed());
    assert_eq!(delta.inserted(), [0]);
    assert_eq!(delta.added_sources(), ["local"]);
    assert_eq!(delta.previous_index(0), None);
    assert_eq!(delta.previous_index(1), Some(0));
    assert!(Arc::ptr_eq(&old.layers()[0].data, &editor.layers()[1].data));
    doc["layers"].as_array_mut().unwrap().insert(0, dot.clone());
    doc["layers"][0]["paint"]["circle-color"] = json!("red");
    doc["sources"]["local"] = json!({"type":"geojson","data":{"type":"FeatureCollection","features":[]}});
    doc["state"]["size"] = json!({"default":9});
    compare(&editor, &doc);
    assert!(editor.apply_edits([LayerEdit::remove_source("local")]).is_err());
    let delta = editor
        .apply_edits([
            LayerEdit::paint("dot", "circle-color", "blue"),
            LayerEdit::remove_layer("dot"),
            LayerEdit::add_layer(dot, None),
            LayerEdit::set_state_default("size", 5),
        ])
        .unwrap();
    assert_eq!(delta.removed(), [0]);
    assert_eq!(delta.inserted(), [1]);
    assert_eq!(delta.previous_index(1), None);
    assert_eq!(editor.layer_index("dot"), Some(1));
    doc["layers"].as_array_mut().unwrap().reverse();
    doc["layers"][1]["paint"].as_object_mut().unwrap().shift_remove("circle-color");
    doc["state"]["size"]["default"] = json!(5);
    compare(&editor, &doc);
    let delta = editor
        .apply_edits([
            LayerEdit::remove_source("local"),
            LayerEdit::remove_layer("dot"),
            LayerEdit::remove_layer("base"),
            LayerEdit::remove_state_declaration("size"),
        ])
        .unwrap();
    assert!(delta.order_changed());
    assert_eq!(delta.removed(), [0, 1]);
    assert_eq!(delta.removed_sources(), ["local"]);
    assert!(editor.layers().is_empty() && editor.ids.is_empty() && editor.members.is_empty());
    editor.readers.assert_matches(&[]);
    editor.add_layer(json!({"id":"base","type":"background"}), None).unwrap();
    assert_eq!(editor.layer_index("base"), Some(0));
}

#[test]
fn insert_validation_matches_full_document_and_rolls_back_all_operations() {
    let doc = json!({"version":8,"sources":{"s":{"type":"vector","tiles":["tile"]},
        "g":{"type":"geojson","data":{"type":"Point","coordinates":[0,0]}}},
        "layers":[{"id":"base","type":"background"}]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    for bad in [
        json!({"id":"new","type":"line","source":"s"}),
        json!({"id":"new","type":"circle","source":"missing"}),
        json!({"id":"new","type":"hillshade","source":"g"}),
        json!({"id":"new","type":"circle","source":"g","minzoom":-1}),
        json!({"id":"new","type":"circle","source":"g","paint":{"circle-radius":-1}}),
        json!({"id":"new","type":"line","source":"g","paint":{"line-gradient":["interpolate",["linear"],["line-progress"],0,"red",1,"blue"]}}),
        json!({"id":"new","type":"circle","source":"g","filter":["==",["feature-state","on"],true]}),
        json!({"id":"new","type":"background","paint":{"background-color":["wat",false]}}),
    ] {
        let mut full = doc.clone();
        full["layers"][0] = bad.clone();
        let expected: Vec<_> =
            validation::validate(&full).into_iter().filter(|d| d.severity == Severity::Error).collect();
        assert!(!expected.is_empty(), "{bad}");
        let errors = editor
            .apply_edits([
                LayerEdit::set_state_default("k", true),
                LayerEdit::remove_layer("base"),
                add_geojson("temp", false),
                LayerEdit::add_layer(bad.clone(), None),
            ])
            .unwrap_err();
        assert!(expected.iter().all(|d| errors.iter().any(|e| e == d)), "{bad} {expected:?} {errors:?}");
        assert!(!editor.sources.contains_key("temp") && editor.state_defaults().values().get("k").is_none());
        compare(&editor, &doc);
    }
    assert!(editor.add_layer(doc["layers"][0].clone(), None).is_err());
    assert!(editor.add_layer(json!({"id":"x","ref":"base"}), None).is_err());
    assert!(
        editor
            .apply_edits([
                LayerEdit::remove_layer("base"),
                LayerEdit::add_layer(doc["layers"][0].clone(), Some("base"))
            ])
            .is_err()
    );
    compare(&editor, &doc);
}

#[test]
fn repeated_membership_changes_match_fresh_groups_and_lookups() {
    let mut doc = sample();
    doc["sources"] = json!({"s":{"type":"geojson"},"t":{"type":"geojson"}});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let mut state = 3581u32;
    let mut choose = |n: usize| {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        (state >> 10) as usize % n
    };
    for turn in 0..180 {
        let layers = doc["layers"].as_array_mut().unwrap();
        let n = layers.len();
        let i = choose(n);
        let id = layers[i]["id"].as_str().unwrap().to_owned();
        let old: Vec<_> = editor.layers.iter().map(|l| l.id().to_owned()).collect();
        let delta = match choose(5) {
            0 if n > 1 => {
                layers.remove(i);
                editor.remove_layer(&id).unwrap()
            }
            1 if n < 20 => {
                let layer = json!({"id":format!("new-{turn}"),"type":"line","source":"s","filter":choose(2)==1,"minzoom":choose(3)});
                layers.insert(i, layer.clone());
                editor.add_layer(layer, Some(&id)).unwrap()
            }
            2 if layers[i]["type"] == "line" => {
                layers[i]["filter"] = json!(choose(2) == 1);
                editor.set_filter(&id, layers[i]["filter"].clone()).unwrap()
            }
            _ => {
                let layer = layers.remove(i);
                let j = choose(n);
                let delta = editor.move_layer(&id, layers.get(j).and_then(|l| l["id"].as_str())).unwrap();
                layers.insert(j, layer);
                delta
            }
        };
        for (i, l) in editor.layers.iter().enumerate() {
            assert_eq!(editor.layer_index(l.id()), Some(i));
            assert_eq!(delta.previous_index(i), old.iter().position(|s| s == l.id()));
        }
        compare(&editor, &doc);
    }
}

#[test]
fn source_metadata_tracks_generations_without_retaining_payloads() {
    let mut editor =
        LayerEditor::new(&json!({"sources":{"g":{"type":"geojson","data":{"large":"payload"}}},"layers":[]})).unwrap();
    assert!(editor.sources["g"].get("data").is_none());
    let changes = editor
        .apply_edits([
            add_geojson("temp", false),
            LayerEdit::remove_source("temp"),
            LayerEdit::remove_source("g"),
            add_geojson("g", true),
        ])
        .unwrap();
    assert!(!changes.order_changed());
    assert_eq!(changes.added_sources(), ["g"]);
    assert_eq!(changes.removed_sources(), ["g"]);
    assert!(editor.sources["g"]["lineMetrics"] == true);
}

#[test]
fn source_membership_validates_the_final_graph_and_rolls_back() {
    let base = json!({"version":8,"sources":{},"layers":[]});
    let mut editor = LayerEditor::new(&base).unwrap();
    let add = |kind: &str| {
        let source = Source::parse("tiles", json!({"type":kind,"tiles":["test://tile"]})).unwrap();
        LayerEdit::add_source("tiles", &source).unwrap()
    };
    let remove = || LayerEdit::remove_source("tiles");
    let roads = json!({"id":"roads","source":"tiles","source-layer":"road","type":"line"});
    assert!(editor.apply_edits([add("vector"), add("raster")]).is_err());
    let delta = editor.apply_edits([LayerEdit::add_layer(roads.clone(), None), add("vector")]).unwrap();
    assert_eq!(delta.added_sources(), ["tiles"]);
    assert!(editor.apply_edits([remove()]).is_err());
    assert!(editor.apply_edits([remove(), add("raster")]).is_err());
    compare(
        &editor,
        &json!({"version":8,"sources":{"tiles":{"type":"vector","tiles":["test://tile"]}},"layers":[roads]}),
    );
    let delta = editor.apply_edits([remove(), LayerEdit::remove_layer("roads")]).unwrap();
    assert_eq!(delta.removed_sources(), ["tiles"]);
    assert!(editor.apply_edits([remove()]).is_err());
    compare(&editor, &base);
}

#[test]
fn stored_fields_match_the_compact_declaration_byte_for_byte() {
    let raw = json!({
        "metadata": {"note": "ignored"},
        "paint": {"line-width": 2.0, "line-color": "#fff"},
        "layout": null,
        "filter": ["==", ["get", "name"], "橋\n\""],
        "source-layer": "road",
        "maxzoom": 19,
        "source": "s",
        "minzoom": 0,
        "type": "line",
        "id": "a",
        "extension": true
    });
    let expected = json!({
        "id": "a", "type": "line", "source": "s", "source-layer": "road",
        "filter": raw["filter"], "layout": null, "paint": raw["paint"], "minzoom": 0, "maxzoom": 19
    });
    assert_eq!(&*Definition::new(0, &raw, None).unwrap().json, expected.to_string());
}

#[test]
fn stored_ref_matches_the_expanded_declaration() {
    let parent = json!({
        "id": "parent", "type": "line", "source": "s", "filter": null, "minzoom": 3,
        "paint": {"line-color": "red"}
    });
    let child = json!({
        "id": "child", "ref": "parent", "source": "ignored", "filter": true, "maxzoom": 14,
        "paint": {"line-width": 2}, "metadata": {"note": "ignored"}
    });
    let expanded = json!({
        "id": "child", "type": "line", "source": "s", "filter": null, "minzoom": 3, "maxzoom": 14,
        "paint": {"line-width": 2}
    });
    let stored = Definition::new(0, &child, Some(&parent)).unwrap();
    let expected = Definition::new(0, &expanded, None).unwrap();
    assert_eq!(stored.json, expected.json);
    assert_eq!(stored.fingerprint, expected.fingerprint);
}

#[test]
fn paint_changes_follow_survivors_and_report_only_final_differences() {
    let doc = json!({"version":8,"state":{"ink":{"default":"red"},"alpha":{"default":0.5}},
        "layers":[{"id":"a","type":"fill","source":"s","paint":{
            "fill-color":["global-state","ink"], "fill-opacity":["global-state","alpha"]}},
            {"id":"b","type":"background"}]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let changes = editor.set_state_default("alpha", 0.75).unwrap();
    assert!(changes.changed_paint_properties(0).eq(["fill-opacity"]));
    let changes = editor
        .apply_edits([
            LayerEdit::paint("a", Paint::FillColor, "blue"),
            LayerEdit::paint("a", Paint::FillOpacity, 1),
            LayerEdit::paint("a", Paint::FillOpacity, json!(["global-state", "alpha"])),
            LayerEdit::set_state_default("ink", "green"),
            LayerEdit::paint("a", "fill-opacity-transition", json!({"duration": 125})),
            LayerEdit::paint("b", Paint::BackgroundOpacity, 0.6),
            LayerEdit::move_layer("b", Some("a")),
        ])
        .unwrap();
    assert!(changes.changed_paint_properties(0).eq(["background-opacity"]));
    assert!(changes.changed_paint_properties(1).eq(["fill-color", "fill-opacity-transition"]));
    assert!(changes.changed_paint_properties(2).next().is_none());
    let changes = editor.set_paint_property("a", Paint::FillColor, J::Null).unwrap();
    assert!(changes.changed_paint_properties(1).eq(["fill-color"]));
    let changes = editor.remove_state_declaration("alpha").unwrap();
    assert!(changes.changed_paint_properties(1).eq(["fill-opacity"]));
}

#[test]
fn paint_changes_find_late_reads_and_ignore_restored_defaults() {
    let mut editor = LayerEditor::new(&json!({"version":8,
        "state":{"a":{"default":0.1},"b":{"default":0.2},"c":{"default":"red"}},
        "layers":[{"id":"p","type":"fill","source":"s","paint":{
            "fill-opacity":["case",["==",["id"],1],["global-state","a"],["global-state","b"]],
            "fill-color":["global-state","c"]
        }}]
    }))
    .unwrap();
    let changes = editor
        .apply_edits([
            LayerEdit::set_state_default("c", "green"),
            LayerEdit::set_state_default("b", 0.8),
            LayerEdit::set_state_default("c", "red"),
            LayerEdit::set_state_default("another", 1),
        ])
        .unwrap();
    assert_eq!(changes.changed_defaults(), ["another", "b"]);
    assert!(changes.changed_paint_properties(0).eq(["fill-opacity"]));
}

#[test]
fn paint_edits_retain_unaffected_programs_across_default_changes() {
    let mut doc = json!({"version":8,"state":{"ink":{"default":"red"},"alpha":{"default":0.2}},
        "layers":[{"id":"a","type":"fill","source":"s","paint":{
            "fill-color":["match",["id"],1,"blue",["global-state","ink"]],
            "fill-opacity":["global-state","alpha"]}}]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let old = editor.layers()[0].clone();
    let same = |a: &Layer, b: &Layer, key: Paint| {
        core::ptr::eq(a.paint(key).as_expression().unwrap(), b.paint(key).as_expression().unwrap())
    };
    editor.set_state_default("alpha", 0.7).unwrap();
    doc["state"]["alpha"]["default"] = json!(0.7);
    compare(&editor, &doc);
    assert!(same(&old, &editor.layers()[0], Paint::FillColor));
    assert!(!same(&old, &editor.layers()[0], Paint::FillOpacity));
    editor.set_paint_property("a", Paint::FillOpacity, 0.3).unwrap();
    doc["layers"][0]["paint"]["fill-opacity"] = json!(0.3);
    assert!(same(&old, &editor.layers()[0], Paint::FillColor));
    compare(&editor, &doc);
    editor
        .apply_edits([LayerEdit::set_state_default("ink", "green"), LayerEdit::paint("a", Paint::FillOpacity, J::Null)])
        .unwrap();
    doc["state"]["ink"]["default"] = json!("green");
    doc["layers"][0]["paint"].as_object_mut().unwrap().remove("fill-opacity");
    assert!(!same(&old, &editor.layers()[0], Paint::FillColor));
    compare(&editor, &doc);
}

#[test]
fn parse_with_editor_shares_validated_layers_and_matches_parse() {
    let mut doc = json!({
        "version": 8,
        "state": {"ink": {"default": "red"}},
        "sources": {
            "g": {
                "type": "geojson",
                "lineMetrics": true,
                "cluster": true,
                "clusterProperties": {"sum": ["+", ["get", "v"]]},
                "data": {"type": "FeatureCollection", "features": []}
            },
            "v": {"type": "video", "urls": ["https://example.invalid/a.mp4"], "coordinates": [[0, 1], [1, 1], [1, 0], [0, 0]]}
        },
        "layers": [
            {
                "id": "base",
                "type": "line",
                "source": "g",
                "filter": ["==", ["get", "kind"], "road"],
                "paint": {"line-color": ["global-state", "ink"], "line-width": 2}
            },
            {
                "id": "child",
                "ref": "base",
                "paint": {"line-color": "blue"}
            }
        ]
    });

    let (style, editor) = crate::style::Style::parse_with_editor(doc.clone()).unwrap();
    let mut editor = editor.expect("validated style produces an editor");
    assert_eq!(style.layers().len(), 2);
    assert_eq!(editor.layers().len(), 2);
    for (a, b) in style.layers().iter().zip(editor.layers().iter()) {
        assert!(alloc::sync::Arc::ptr_eq(&a.data, &b.data));
        assert_eq!(a.layout_group_index(), b.layout_group_index());
        assert_eq!(a.layout_zoom_group_index(), b.layout_zoom_group_index());
    }
    compare(&editor, &doc);

    let (from_str, editor_str) = crate::style::Style::parse_with_editor_str(&doc.to_string()).unwrap();
    assert_eq!(from_str.layers().len(), style.layers().len());
    compare(&editor_str.unwrap(), &doc);

    editor
        .apply_edits([
            LayerEdit::set_state_default("ink", "green"),
            LayerEdit::paint("child", Paint::LineWidth, 4),
            LayerEdit::add_layer(
                json!({"id": "top", "type": "line", "source": "g", "paint": {"line-gradient": ["interpolate", ["linear"], ["line-progress"], 0, "red", 1, "blue"]}}),
                None,
            ),
        ])
        .unwrap();
    doc["state"]["ink"]["default"] = json!("green");
    doc["layers"][1]["paint"]["line-width"] = json!(4);
    doc["layers"].as_array_mut().unwrap().push(json!({
        "id": "top",
        "type": "line",
        "source": "g",
        "paint": {"line-gradient": ["interpolate", ["linear"], ["line-progress"], 0, "red", 1, "blue"]}
    }));
    compare(&editor, &doc);
}

#[test]
fn parse_with_editor_errors_match_parse_and_deep_metadata_returns_none_editor() {
    let invalid_cases = [
        json!({"version": 7, "sources": {}, "layers": []}),
        json!({"version": 8, "sources": {}, "layers": [{"id": "a", "type": "line", "source": "missing"}]}),
        json!({"version": 8, "sources": {"s": {"type": "vector"}}, "layers": [
            {"id": "a", "type": "line", "source": "s", "source-layer": "l"},
            {"id": "a", "type": "line", "source": "s", "source-layer": "l"}
        ]}),
        json!({"version": 8, "sources": {"s": {"type": "vector"}}, "layers": [
            {"id": "a", "type": "line", "source": "s", "source-layer": "l", "paint": {"line-width": ["unknown-op"]}}
        ]}),
        json!({"version": 8, "sources": {"g": {"type": "geojson", "data": 123}}, "layers": []}),
    ];
    for doc in invalid_cases {
        let expected = crate::style::Style::parse(&doc).err().unwrap();
        let actual = crate::style::Style::parse_with_editor(&doc).err().unwrap();
        assert_eq!(actual, expected);
    }

    assert!(crate::style::Style::parse_with_editor_str("{").is_err());
    let deep_json =
        format!("{{\"version\":8,\"sources\":{{}},\"layers\":[],\"metadata\":{}{}}}", "[".repeat(140), "]".repeat(140));
    assert!(crate::style::Style::parse_with_editor_str(&deep_json).is_err());

    // An over-nested unvalidated metadata extension still passes Style::parse but skips the editor.
    let mut deep = J::Null;
    for _ in 0..135 {
        deep = J::Array(vec![deep]);
    }
    let doc = json!({
        "version": 8,
        "sources": {},
        "layers": [{"id": "bg", "type": "background", "metadata": deep}]
    });
    assert!(crate::style::Style::parse(&doc).is_ok());
    let (style, editor) = crate::style::Style::parse_with_editor(&doc).unwrap();
    assert_eq!(style.layers().len(), 1);
    assert!(editor.is_none());
}
