use super::*;
use crate::EvalContext;
use serde_json::json;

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
    for (a, b) in editor.layers().iter().zip(&fresh) {
        assert_eq!(a.id(), b.id());
        assert_eq!(a.layout_group_index(), b.layout_group_index(), "layout of {}", a.id());
        assert_eq!(a.layout_zoom_group_index(), b.layout_zoom_group_index(), "zoom of {}", a.id());
        assert_eq!((a.min_zoom(), a.max_zoom()), (b.min_zoom(), b.max_zoom()));
        for zoom in [0., 1., 4., 6., 12.] {
            let ctx = EvalContext::at_zoom(zoom);
            assert_eq!(a.is_hidden(&ctx), b.is_hidden(&ctx));
            assert_eq!(a.filter().map(|f| f.evaluate(&ctx).to_json()), b.filter().map(|f| f.evaluate(&ctx).to_json()));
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
    assert_eq!(changes.edited, [1, 2, 5]);
    assert_eq!(changes.affected, [1, 2, 3, 4, 5]);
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
        LayerEdit::Paint { id: "d", property: "circle-radius", value: J::Null },
        LayerEdit::Paint { id: "d", property: "line-color-transition", value: json!({}) },
        LayerEdit::Paint { id: "d", property: "line-opacity", value: json!(1.2) },
        LayerEdit::Paint { id: "d", property: "line-width", value: json!(["+", 1, "bad"]) },
        LayerEdit::Layout { id: "d", property: "visibility", value: json!("invalid") },
        LayerEdit::Layout { id: "d", property: "circle-radius", value: J::Null },
        LayerEdit::Filter { id: "d", filter: json!(["=="]) },
        LayerEdit::Filter { id: "d", filter: json!(["==", ["feature-state", "x"], 1]) },
        LayerEdit::ZoomRange { id: "d", min: Some(f64::NAN), max: None },
        LayerEdit::ZoomRange { id: "d", min: None, max: Some(25.) },
    ] {
        let errors = editor
            .apply_edits([
                LayerEdit::Paint { id: "b", property: "line-color", value: json!("blue") },
                LayerEdit::Filter { id: "a", filter: json!(false) },
                bad,
            ])
            .unwrap_err();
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
}

#[test]
fn successive_paint_edits_preserve_siblings_and_match_fresh_layers() {
    let mut doc = json!({"layers":[
        {"id":"a","type":"line","source":"s","filter":true,
         "paint":{"line-width":["+",1,["number",["get","w"],4]],"line-opacity":0.4}},
        {"id":"b","ref":"a","paint":{"line-opacity":0.8}}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let before = editor.clone();
    let width = |e: &LayerEditor| e.layers()[0].paint("line-width").as_expression().unwrap().compiled.clone().unwrap();
    let paint = |value| LayerEdit::Paint { id: "a", property: "line-opacity", value };
    assert_eq!(editor.apply_edits([paint(json!(0.7)), paint(json!(0.4))]).unwrap(), LayerChanges::default());
    assert_eq!(editor.apply_edits([paint(J::Null), paint(json!(0.4))]).unwrap(), LayerChanges::default());
    for value in [
        json!(0.75),
        json!(["step", ["zoom"], 0.2, 5, 0.9]),
        json!({"stops":[[0,0.1],[12,0.9]]}),
        json!(["case", ["boolean", ["feature-state", "hover"], false], 0.2, 0.6]),
        J::Null,
    ] {
        let changes = editor.apply_edits([paint(json!("bad")), paint(value.clone())]).unwrap();
        assert_eq!(changes.edited, [0]);
        assert_eq!(changes.paint_only, [0]);
        assert_eq!(changes.affected, [0, 1]);
        if value.is_null() {
            doc["layers"][0]["paint"].as_object_mut().unwrap().shift_remove("line-opacity");
        } else {
            doc["layers"][0]["paint"]["line-opacity"] = value.clone();
        }
        compare(&editor, &doc);
        let (fresh, errors) = CompiledLayers::compile(&doc);
        assert!(errors.is_empty(), "{errors:?}");
        let layer = &editor.layers()[0];
        for k in ["line-opacity", "line-width"] {
            assert_eq!(layer.paint_properties().declared(k), fresh[0].paint_properties().declared(k));
            assert_eq!(layer.paint(k).dependencies(), fresh[0].paint(k).dependencies());
            for z in [0., 6., 12.] {
                let ctx = EvalContext::at_zoom(z);
                assert_eq!(layer.paint(k).evaluate(&ctx).to_json(), fresh[0].paint(k).evaluate(&ctx).to_json());
            }
        }
        assert!(Arc::ptr_eq(&width(&before), &width(&editor)));
        assert!(Arc::ptr_eq(&before.layers()[1].data, &editor.layers()[1].data));
        assert_eq!(editor.apply_edits([paint(value)]).unwrap(), LayerChanges::default());
    }
    assert_eq!(before.layers()[0].paint("line-opacity").evaluate(&EvalContext::default()).as_f64(), Some(0.4));
}

#[test]
fn mixed_edits_keep_paint_across_layout_changes_and_track_geometry() {
    let mut editor = LayerEditor::new(&sample()).unwrap();
    let width = |value| LayerEdit::Paint { id: "a", property: "line-width", value };
    let color = |value| LayerEdit::Paint { id: "a", property: "line-color", value };
    let changes = editor
        .apply_edits([
            width(json!(["distance",{"type":"Point","coordinates":[0,0]}])),
            LayerEdit::Filter { id: "a", filter: json!(false) },
            color(json!("blue")),
            LayerEdit::Paint { id: "b", property: "line-width", value: json!(2) },
        ])
        .unwrap();
    assert_eq!(changes.paint_only, [3]);
    assert!(editor.layers()[1].needs_geometry());
    let group = editor.layers()[3].layout_group_index();
    assert_ne!(group, 0);
    editor.apply_edits([LayerEdit::Paint { id: "b", property: "line-width", value: json!(5) }]).unwrap();
    assert_eq!(editor.layers()[3].layout_group_index(), group);
    editor.apply_edits([LayerEdit::Layout { id: "a", property: "line-cap", value: json!("round") }]).unwrap();
    editor.apply_edits([width(J::Null)]).unwrap();
    assert!(!editor.layers()[1].needs_geometry());
    assert!(editor.layers()[1].paint_properties().is_set("line-color"));
    assert_eq!(editor.apply_edits([color(json!("blue"))]).unwrap(), LayerChanges::default());
    editor.apply_edits([color(J::Null)]).unwrap();
    assert_eq!(editor.apply_edits([color(json!("red")), color(J::Null)]).unwrap(), LayerChanges::default());
}

#[test]
fn paint_fallbacks_clear_only_after_the_last_repair() {
    let mut editor = LayerEditor::new(&json!({"layers":[{"id":"a","type":"line",
        "paint":{"line-opacity":["+",1,"bad"],"line-width":["get"]}}]}))
    .unwrap();
    let set = |property, value| LayerEdit::Paint { id: "a", property, value };
    assert!(editor.layers()[0].has_uncompiled_inputs());
    editor.apply_edits([set("line-opacity", json!(0.5))]).unwrap();
    assert!(editor.layers()[0].has_uncompiled_inputs());
    editor.apply_edits([set("line-width", J::Null)]).unwrap();
    assert!(!editor.layers()[0].has_uncompiled_inputs());
}

#[test]
fn raster_resampling_aliases_are_exclusive_in_the_final_batch() {
    let doc = json!({"layers":[
        {"id":"r","type":"raster","paint":{"raster-resampling":"linear"}},
        {"id":"b","type":"background"}
    ]});
    let mut editor = LayerEditor::new(&doc).unwrap();
    let alias = LayerEdit::Paint { id: "r", property: "resampling", value: json!("nearest") };
    let other = LayerEdit::Paint { id: "b", property: "background-opacity", value: json!(0.5) };
    let errors = editor.apply_edits([other, alias.clone()]).unwrap_err();
    assert!(errors.iter().any(|e| e.code == DiagnosticCode::Structure && e.path == "layers[0].paint"));
    assert!(!editor.layers()[1].paint_properties().is_set("background-opacity"));
    assert!(!editor.layers()[0].paint_properties().is_set("resampling"));
    let clear = LayerEdit::Paint { id: "r", property: "raster-resampling", value: J::Null };
    editor.apply_edits([alias, clear]).unwrap();
    assert!(editor.layers()[0].paint_properties().is_set("resampling"));
    assert!(!editor.layers()[0].paint_properties().is_set("raster-resampling"));
}
