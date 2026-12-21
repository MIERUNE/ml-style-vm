#![cfg(feature = "internal-testing")]

use ml_style_vm::{
    Environment, Feature, Properties, TagTable, Value,
    internal_testing::{PaintColumn, write_paint_columns},
    style::{CompiledLayers, Paint},
};
use serde_json::json;
use std::sync::Arc;

fn tagged(width: f64, kind: &str) -> Feature {
    let table =
        TagTable::new(vec!["w".into(), "k".into()], vec![Value::Number(width), Value::from(kind)], vec![0, 0, 1, 1]);
    Feature::new(Properties::tags(Arc::new(table), 0..4))
}

#[test]
fn both_endpoints_match_scans_across_dictionaries_and_state_changes() {
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a", "type":"line", "source":"s", "paint":{
            "line-width":["step",["zoom"],["number",["get","w"],1],15,["+",2,["number",["get","w"],1]]],
            "line-color":["step",["zoom"],["match",["get","k"],"A","rgba(255,0,0,0.5)","blue"],
                          15,["match",["get","k"],"B","cyan","green"]],
            "line-opacity":["case",["boolean",["feature-state","on"],false],0.7,0.2]
        }
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let plan = layers[0].property_plan([Paint::LineWidth, Paint::LineColor, Paint::LineWidth, Paint::LineOpacity]);
    let features = [tagged(3., "A"), Feature::new(Properties::default()), tagged(7., "B")];
    let indices = [2, 0, 1, 2, 2, 0];
    let Value::Object(state) = Value::from_json(&json!({"on":true})) else { unreachable!() };
    let lookup = |i| (i == 0).then_some(state.as_ref());
    let mut lookups = Vec::new();
    let mut width = [[0.; 2]; 6];
    let mut color = [[[0.; 4]; 2]; 6];
    let mut repeated = [[0.; 2]; 6];
    let mut opacity = [[0.; 2]; 6];
    write_paint_columns(
        &plan,
        &Environment::at_zoom(14.),
        &features,
        &indices,
        |i| {
            lookups.push(i);
            lookup(i)
        },
        &mut [
            PaintColumn::Number(&mut width),
            PaintColumn::Color(&mut color),
            PaintColumn::Number(&mut repeated),
            PaintColumn::Number(&mut opacity),
        ],
    );
    assert_eq!(lookups, indices);
    assert_eq!(width, repeated);
    assert_eq!(width[0], [7., 9.]);
    assert_eq!(width[2], [1., 3.]);
    assert_eq!(color[1][0], [0.5, 0., 0., 0.5]);
    for end in 0..2 {
        let mut scan = plan.scan(&Environment::at_zoom(14. + end as f64));
        for (row, &id) in indices.iter().enumerate() {
            let values = scan.evaluate_with_state(&features[id], lookup(id));
            assert_eq!(width[row][end], values[0].as_f64().unwrap() as f32);
            assert_eq!(color[row][end], values[1].as_color().unwrap().premultiplied_rgba().map(|v| v as f32));
            assert_eq!(opacity[row][end], values[3].as_f64().unwrap() as f32);
        }
    }
}

#[test]
fn cached_pairs_do_not_cross_tag_tables() {
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a", "type":"line", "source":"s", "paint":{
            "line-width":["step",["zoom"],["+",["number",["get","w"]],["match",["get","k"],"A",1,2]],
                          15,["*",3,["number",["get","w"]]]],
            "line-color":["step",["zoom"],["match",["get","k"],"A","red","blue"],
                          15,["match",["get","k"],"A","green","cyan"]]
        }
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let plan = layers[0].property_plan([Paint::LineWidth, Paint::LineColor]);
    // The table-local tag IDs are identical. Repeat past the admission
    // threshold of each row cache, then switch tables and return.
    let features = [tagged(3., "A"), tagged(7., "B")];
    let ids = [0, 0, 0, 0, 0, 1, 1, 1, 1, 1, 0, 0, 0, 0, 0];
    let mut widths = [[0.; 2]; 15];
    let mut colors = [[[0.; 4]; 2]; 15];
    write_paint_columns(
        &plan,
        &Environment::at_zoom(14.),
        &features,
        &ids,
        |_| None,
        &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut colors)],
    );
    for end in 0..2 {
        let mut scan = plan.scan(&Environment::at_zoom(14. + end as f64));
        for (row, &id) in ids.iter().enumerate() {
            let expected = scan.evaluate(&features[id]);
            assert_eq!(widths[row][end], expected[0].as_f64().unwrap() as f32);
            assert_eq!(colors[row][end], expected[1].as_color().unwrap().premultiplied_rgba().map(|v| v as f32));
        }
    }
    assert_eq!(widths[4], [4., 9.]);
    assert_eq!(widths[9], [9., 21.]);
    assert_eq!(widths[14], [4., 9.]);
    assert_ne!(colors[4], colors[9]);
    assert_eq!(colors[4], colors[14]);
}

#[test]
fn single_endpoint_accepts_empty_selections_and_literal_defaults() {
    let (layers, _) = CompiledLayers::compile(&json!({"layers":[{"id":"a","type":"line","source":"s"}]}));
    let plan = layers[0].property_plan([Paint::LineWidth]);
    let env = Environment::at_zoom(8.);
    write_paint_columns::<1>(&plan, &env, &[], &[], |_| unreachable!(), &mut [PaintColumn::Number(&mut [])]);
    let mut result = [[0.]; 1];
    write_paint_columns(&plan, &env, &[tagged(7., "B")], &[0], |_| None, &mut [PaintColumn::Number(&mut result)]);
    assert_eq!(result, [[1.]]);
}

#[test]
#[should_panic(expected = "column.len()")]
fn rejects_misaligned_output_before_writing() {
    let (layers, _) = CompiledLayers::compile(&json!({"layers":[{"id":"a","type":"line","source":"s"}]}));
    let plan = layers[0].property_plan([Paint::LineWidth]);
    write_paint_columns::<2>(
        &plan,
        &Environment::at_zoom(8.),
        &[],
        &[0],
        |_| None,
        &mut [PaintColumn::Number(&mut [])],
    );
}

#[test]
#[should_panic(expected = "color paint")]
fn rejects_mismatched_output_types() {
    let (layers, _) = CompiledLayers::compile(&json!({"layers":[{"id":"a","type":"line","source":"s"}]}));
    let plan = layers[0].property_plan([Paint::LineWidth]);
    write_paint_columns(
        &plan,
        &Environment::at_zoom(8.),
        &[tagged(1., "A")],
        &[0],
        |_| None,
        &mut [PaintColumn::Color(&mut [[[0.; 4]; 1]; 1])],
    );
}
