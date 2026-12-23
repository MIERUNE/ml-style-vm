#![cfg(feature = "paint-columns")]

use ml_style_vm::{
    CanonicalTileId, Environment, Feature, GeometryType, Properties, TagTable, Value,
    plan::{PaintColumn, PaintError, PaintScan, PaintType, PropertyPlan},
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
    PaintScan::new(&plan, &Environment::at_zoom(14.))
        .unwrap()
        .write(
            None,
            indices.iter().map(|&i| {
                lookups.push(i);
                (&features[i], lookup(i))
            }),
            &mut [
                PaintColumn::Number(&mut width),
                PaintColumn::Color(&mut color),
                PaintColumn::Number(&mut repeated),
                PaintColumn::Number(&mut opacity),
            ],
        )
        .unwrap();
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
fn bucket_rows_borrow_geometry_at_the_supplied_tile() {
    let (layers, diagnostics) = CompiledLayers::compile(&json!({"layers":[{
        "id":"roads", "type":"line", "source":"s", "paint":{
            "line-width":["case", ["<", ["distance", {"type":"Point","coordinates":[0,0]}], 1000], 7, 2]
        }
    }]}));
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    let plan = layers[0].property_plan([Paint::LineWidth]);
    let feature = Feature::default()
        .with_geometry_type(GeometryType::LineString)
        .with_geometry(vec![vec![[4096., 4096.], [5000., 4096.]]]);
    let mut width = [[0.]; 1];
    let env = Environment::at_zoom(1.5);
    let mut scan = PaintScan::new(&plan, &env).unwrap();
    for (tile, expected) in [(CanonicalTileId { z: 0, x: 0, y: 0 }, 7.), (CanonicalTileId { z: 1, x: 1, y: 0 }, 2.)] {
        scan.write(Some(tile), std::iter::once((&feature, None)), &mut [PaintColumn::Number(&mut width)]).unwrap();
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
    PaintScan::new(&plan, &Environment::at_zoom(14.25))
        .unwrap()
        .write(
            None,
            features.iter().map(|f| (f, None)),
            &mut [PaintColumn::Number(&mut width), PaintColumn::Number(&mut opacity), PaintColumn::Color(&mut color)],
        )
        .unwrap();
    for end in 0..2 {
        let mut scan = plan.scan(&Environment::at_zoom(14.25 + end as f64));
        for (i, f) in features.iter().enumerate() {
            let expected = scan.evaluate(f);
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
#[cfg(feature = "internal-testing")]
fn direct_vm_respects_failed_guards_defaults_and_prepared_colors() {
    use ml_style_vm::internal_testing::{PaintMode, write_paint_rows};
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
            None,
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
                let expected = scan.evaluate(feature);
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
    PaintScan::new(&plan, &Environment::at_zoom(14.))
        .unwrap()
        .write(
            None,
            ids.iter().map(|&i| (&features[i], None)),
            &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut colors)],
        )
        .unwrap();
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
fn reused_scan_rebinds_dictionaries_and_never_reads_a_previous_buffer() {
    let plan = paired_plan();
    let env = Environment::at_zoom(14.);
    let mut scan = PaintScan::new(&plan, &env).unwrap();
    let a = tagged(3., "A");
    let b = tagged(7., "B");
    // The third repeated row is the first reusable offset. A second call
    // with a shorter buffer must neither read that offset nor retain its key.
    for (feature, n) in [(&a, 6), (&a, 0), (&a, 1), (&b, 4), (&a, 3), (&a, 1)] {
        let mut widths = vec![[f64::NAN; 2]; n];
        let mut colors = vec![[[f64::NAN; 4]; 2]; n];
        scan.write(
            None,
            std::iter::repeat_n((feature, None), n),
            &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut colors)],
        )
        .unwrap();
        for end in 0..2 {
            let mut reference = plan.scan(&Environment::at_zoom(14. + end as f64));
            let row = reference.evaluate(feature);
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
    let mut scan = PaintScan::new(&plan, &env).unwrap();
    let feature = tagged(3., "A");
    for delta in [Some(1.), None, Some(2.)] {
        let state = delta.map(|n| ml_style_vm::Object::from_iter([("delta".into(), Value::Number(n))]));
        let mut first = [[f64::NAN]; 1];
        let mut second = first;
        scan.write(
            None,
            std::iter::once((&feature, state.as_ref())),
            &mut [PaintColumn::Number(&mut first), PaintColumn::Number(&mut second)],
        )
        .unwrap();
        assert_eq!(first, [[3. + delta.unwrap_or(0.)]]);
        assert_eq!(second, first);
    }
}

#[test]
fn single_endpoint_accepts_empty_selections_and_literal_defaults() {
    let (layers, _) = CompiledLayers::compile(&json!({"layers":[{"id":"a","type":"line","source":"s"}]}));
    let plan = layers[0].property_plan([Paint::LineWidth]);
    let env = Environment::at_zoom(8.);
    let mut scan = PaintScan::<1>::new(&plan, &env).unwrap();
    scan.write(None, std::iter::empty(), &mut [PaintColumn::<1>::Number(&mut [])]).unwrap();
    let mut result = [[0.]; 1];
    scan.write(None, std::iter::once((&tagged(7., "B"), None)), &mut [PaintColumn::Number(&mut result)]).unwrap();
    assert_eq!(result, [[1.]]);
}

#[test]
fn validate_all_columns_before_reading_features_or_writing() {
    let plan = paired_plan();
    assert_eq!(plan.paint_type(0), Some(PaintType::Number));
    assert_eq!(plan.paint_type(1), Some(PaintType::Color));
    assert_eq!(plan.paint_type(2), None);
    let env = Environment::at_zoom(14.);
    let mut scan = PaintScan::<2>::new(&plan, &env).unwrap();
    let f = tagged(2., "A");
    let rows = || std::iter::once((&f, None)).inspect(|_| panic!("read before validation"));
    let mut widths = [[42_f32; 2]];
    let mut colors = [[[0.; 4]; 2]; 1];
    assert_eq!(scan.write(None, rows(), &mut [PaintColumn::Number(&mut widths)]), Err(PaintError::ColumnCount));
    assert_eq!(
        scan.write(None, rows(), &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut [])]),
        Err(PaintError::ColumnLength(1))
    );
    assert_eq!(
        scan.write(None, rows(), &mut [PaintColumn::Number(&mut widths), PaintColumn::Number(&mut [[1.; 2]])]),
        Err(PaintError::ColumnType(1))
    );
    assert_eq!(widths, [[42.; 2]]);
    scan.write(
        None,
        std::iter::once((&f, None)),
        &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut colors)],
    )
    .unwrap();
    assert_eq!(widths, [[3., 6.]]);
}

#[test]
fn reject_invalid_plans_and_zooms() {
    let env = Environment::at_zoom(14.);
    let plan = paired_plan();
    assert!(matches!(PaintScan::<0>::new(&plan, &env), Err(PaintError::EndpointCount)));
    assert!(matches!(PaintScan::<3>::new(&plan, &env), Err(PaintError::EndpointCount)));
    assert!(matches!(PaintScan::<2>::new(&plan, &Environment::at_zoom(f64::NAN)), Err(PaintError::InvalidZoom)));
    let plan = PropertyPlan::new(&[Value::Number(1.).into(), Value::Null.into()]);
    assert_eq!(plan.paint_type(1), None);
    assert!(matches!(PaintScan::<1>::new(&plan, &env), Err(PaintError::UnsupportedOutput(1))));
}

#[test]
fn legacy_stops_have_typed_outputs() {
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a","type":"line","source":"s","paint":{
            "line-width":{"stops":[[1,2],[5,6]]},
            "line-color":{"stops":[[1,"red"],[5,"blue"]]}
        }
    }]}));
    assert!(errors.is_empty(), "{errors:?}");
    let plan = layers[0].property_plan([Paint::LineWidth, Paint::LineColor]);
    let env = Environment::at_zoom(1.);
    let mut scan = PaintScan::<1>::new(&plan, &env).unwrap();
    let mut widths = [[0_f64]];
    let mut colors = [[[0.; 4]]];
    scan.write(
        None,
        std::iter::once((&Feature::default(), None)),
        &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut colors)],
    )
    .unwrap();
    assert_eq!(widths, [[2.]]);
    assert_eq!(colors, [[[1., 0., 0., 1.]]]);
}

#[test]
fn inaccurate_iterator_size_is_an_error() {
    struct WrongLength<'a>(&'a Feature, usize, usize);
    impl<'a> Iterator for WrongLength<'a> {
        type Item = (&'a Feature, Option<&'a ml_style_vm::Object>);
        fn next(&mut self) -> Option<Self::Item> {
            self.1 = self.1.checked_sub(1)?;
            Some((self.0, None))
        }
        fn size_hint(&self) -> (usize, Option<usize>) {
            (self.2, Some(self.2))
        }
    }
    impl ExactSizeIterator for WrongLength<'_> {}
    let plan = PropertyPlan::new(&[Value::Number(1.).into()]);
    let env = Environment::at_zoom(14.);
    let mut scan = PaintScan::<1>::new(&plan, &env).unwrap();
    let f = Feature::default();
    for actual in [0, 2] {
        assert_eq!(
            scan.write(None, WrongLength(&f, actual, 1), &mut [PaintColumn::Number(&mut [[0_f32]])]),
            Err(PaintError::RowCount)
        );
    }
}

#[test]
fn a_missing_numeric_fallback_returns_the_row_and_column() {
    let expr =
        ml_style_vm::compile_expression(&json!(["number", ["get", "w"]]), &json!({"type":"number"}), None).unwrap();
    let plan = PropertyPlan::new(&[Value::Number(9.).into(), expr.into()]);
    let env = Environment::at_zoom(0.);
    let mut scan = PaintScan::<1>::new(&plan, &env).unwrap();
    let features = [tagged(3., "A"), Feature::default()];
    let mut first = [[0_f32]; 2];
    let mut second = first;
    let mut columns = [PaintColumn::Number(&mut first), PaintColumn::Number(&mut second)];
    assert_eq!(
        scan.write(None, features.iter().map(|f| (f, None)), &mut columns),
        Err(PaintError::InvalidValue { row: 1, column: 1 })
    );
    scan.write(None, std::iter::repeat_n((&features[0], None), 2), &mut columns).unwrap();
    assert_eq!(second, [[3.], [3.]]);
}
