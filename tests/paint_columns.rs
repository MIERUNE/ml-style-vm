#![cfg(feature = "internal-testing")]

use ml_style_vm::{
    CanonicalTileId, Environment, Feature, GeometryType, Properties, TagTable, Value,
    internal_testing::{PaintColumn, PaintMode, PaintScan, write_paint_columns, write_paint_rows},
    plan::PropertyPlan,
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
            let values = scan.evaluate_with_state(&features[id], lookup(id)).unwrap();
            assert_eq!(width[row][end], values[0].as_f64().unwrap() as f32);
            assert_eq!(color[row][end], values[1].as_color().unwrap().premultiplied_rgba().map(|v| v as f32));
            assert_eq!(opacity[row][end], values[3].as_f64().unwrap() as f32);
        }
    }
}

#[test]
fn bucket_rows_borrow_geometry_at_the_supplied_tile() {
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"roads", "type":"line", "source":"s", "paint":{
            "line-width":["case", ["<", ["distance", {"type":"Point","coordinates":[0,0]}], 1000], 7, 2]
        }
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let plan = layers[0].property_plan([Paint::LineWidth]);
    let feature = Feature::default().with_geometry_type(GeometryType::LineString);
    let mut width = [[0.]; 1];
    let env = Environment::at_zoom(1.5);
    let mut scan = PaintScan::new(&plan, &env);
    for (tile, expected) in [(CanonicalTileId { z: 0, x: 0, y: 0 }, 7.), (CanonicalTileId { z: 1, x: 1, y: 0 }, 2.)] {
        let shape = Shape::new(&feature, tile, vec![vec![[4096., 4096.], [5000., 4096.]]]);
        scan.write_spatial(
            std::iter::once((&feature, None, Some(shape.row()))),
            PaintMode::Direct,
            &mut [PaintColumn::Number(&mut width)],
        );
        assert_eq!(width, [[expected]]);
    }
}

#[test]
fn preserve_line_precision_until_the_renderer_applies_opacity() {
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a","type":"line","source":"s","paint":{
            "line-width":["interpolate",["linear"],["zoom"],12,["number",["get","w"],1],16,4.1],
            "line-opacity":["case",["==",["get","k"],"A"],0.65,0.45],
            "line-color":["interpolate",["linear"],["number",["get","w"],0],0,"#335577",4,"rgba(170,102,34,0.5)"]
        }
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let plan = layers[0].property_plan([Paint::LineWidth, Paint::LineOpacity, Paint::LineColor]);
    let features = [tagged(1.2, "A"), tagged(2.75, "B"), Feature::default()];
    let mut width = [[0_f64; 2]; 3];
    let mut opacity = [[0_f64; 2]; 3];
    let mut color = [[[0_f64; 4]; 2]; 3];
    write_paint_rows(
        &plan,
        &Environment::at_zoom(14.25),
        features.iter().map(|f| (f, None)),
        PaintMode::Direct,
        &mut [PaintColumn::Number(&mut width), PaintColumn::Number(&mut opacity), PaintColumn::Color(&mut color)],
    );
    for end in 0..2 {
        let mut scan = plan.scan(&Environment::at_zoom(14.25 + end as f64));
        for (i, f) in features.iter().enumerate() {
            let expected = scan.evaluate(f).unwrap();
            assert_eq!(width[i][end].to_bits(), expected[0].as_f64().unwrap().to_bits());
            assert_eq!(opacity[i][end].to_bits(), expected[1].as_f64().unwrap().to_bits());
            assert_eq!(
                color[i][end].map(f64::to_bits),
                expected[2].as_color().unwrap().premultiplied_rgba().map(f64::to_bits)
            );
        }
    }
    assert_ne!(opacity[0][0], f64::from(opacity[0][0] as f32));
}

#[test]
fn direct_vm_respects_failed_guards_defaults_and_prepared_colors() {
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a","type":"line","source":"s","paint":{
            "line-width":["number",["get","w"]],
            "line-color":["interpolate",["linear"],["zoom"],
                12,["match",["get","k"],"A","red","blue"],
                16,["match",["get","k"],"A","rgba(3,9,12,0.5)","green"]]
        }
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let plan = layers[0].property_plan([Paint::LineWidth, Paint::LineColor]);
    // Object properties exercise the scalar path even for a single-key program.
    let features = [json!({"w":-0.0,"k":"A"}), json!({"w":"bad","k":"B"}), json!({}), json!({"w":2.25})].map(|obj| {
        let Value::Object(props) = Value::from_json(&obj) else { unreachable!() };
        Feature::new(Properties::Object(props))
    });
    for mode in [PaintMode::Values, PaintMode::Direct] {
        let mut width = [[f64::NAN; 2]; 4];
        let mut color = [[[f64::NAN; 4]; 2]; 4];
        ml_style_vm::internal_testing::counts();
        write_paint_rows(
            &plan,
            &Environment::at_zoom(14.25),
            features.iter().map(|f| (f, None)),
            mode,
            &mut [PaintColumn::Number(&mut width), PaintColumn::Color(&mut color)],
        );
        let [_, _, _, fast, fallback] = ml_style_vm::internal_testing::counts();
        assert!(fast > 0 && fallback > 0, "{fast} fast, {fallback} fallbacks");
        assert_eq!(width[1], [1.; 2]);
        assert_eq!(width[2], [1.; 2]);
        for end in 0..2 {
            let mut scan = plan.scan(&Environment::at_zoom(14.25 + end as f64));
            for (i, feature) in features.iter().enumerate() {
                let expected = scan.evaluate(feature).unwrap();
                assert_eq!(width[i][end].to_bits(), expected[0].as_f64().unwrap().to_bits());
                assert_eq!(
                    color[i][end].map(f64::to_bits),
                    expected[1].as_color().unwrap().premultiplied_rgba().map(f64::to_bits)
                );
            }
        }
    }
}

fn paired_plan() -> PropertyPlan {
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a", "type":"line", "source":"s", "paint":{
            "line-width":["step",["zoom"],["+",["number",["get","w"]],["match",["get","k"],"A",1,2]],
                          15,["*",3,["number",["get","w"]]]],
            "line-color":["step",["zoom"],["match",["get","k"],"A","red","blue"],
                          15,["match",["get","k"],"A","green","cyan"]]
        }
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    layers[0].property_plan([Paint::LineWidth, Paint::LineColor])
}

#[test]
fn cached_pairs_do_not_cross_tag_tables() {
    let plan = paired_plan();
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
            let expected = scan.evaluate(&features[id]).unwrap();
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
fn reused_scan_rebinds_dictionaries_and_never_reads_a_previous_buffer() {
    let plan = paired_plan();
    let env = Environment::at_zoom(14.);
    let mut scan = PaintScan::new(&plan, &env);
    let a = tagged(3., "A");
    let b = tagged(7., "B");
    // The third repeated row is the first reusable offset. A second call
    // with a shorter buffer must neither read that offset nor retain its key.
    for (feature, n, mode) in [
        (&a, 6, PaintMode::Direct),
        (&a, 0, PaintMode::Direct),
        (&a, 1, PaintMode::Values),
        (&b, 4, PaintMode::Direct),
        (&a, 3, PaintMode::Direct),
        (&a, 1, PaintMode::Direct),
    ] {
        let mut widths = vec![[f64::NAN; 2]; n];
        let mut colors = vec![[[f64::NAN; 4]; 2]; n];
        scan.write(
            std::iter::repeat_n((feature, None), n),
            mode,
            &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut colors)],
        );
        for end in 0..2 {
            let mut reference = plan.scan(&Environment::at_zoom(14. + end as f64));
            let row = reference.evaluate(feature).unwrap();
            for i in 0..n {
                assert_eq!(widths[i][end], row[0].as_f64().unwrap());
                assert_eq!(colors[i][end], row[1].as_color().unwrap().premultiplied_rgba());
            }
        }
    }
}

#[test]
fn reused_scan_applies_each_buckets_state_to_shared_outputs() {
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a","type":"line","source":"s","paint":{
            "line-width":["+",["number",["get","w"]],["number",["feature-state","delta"],0]]
        }
    }]}));
    assert!(errors.is_empty(), "{errors:?}");
    let plan = layers[0].property_plan([Paint::LineWidth, Paint::LineWidth]);
    let env = Environment::at_zoom(14.);
    let mut scan = PaintScan::new(&plan, &env);
    let feature = tagged(3., "A");
    for delta in [Some(1.), None, Some(2.)] {
        let state = delta.map(|n| ml_style_vm::Object::from_iter([("delta".into(), Value::Number(n))]));
        let mut first = [[f64::NAN]; 1];
        let mut second = first;
        scan.write(
            std::iter::once((&feature, state.as_ref())),
            PaintMode::Direct,
            &mut [PaintColumn::Number(&mut first), PaintColumn::Number(&mut second)],
        );
        assert_eq!(first, [[3. + delta.unwrap_or(0.)]]);
        assert_eq!(second, first);
    }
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
#[should_panic(expected = "ShapeMismatch")]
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
#[should_panic(expected = "TypeMismatch")]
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

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
