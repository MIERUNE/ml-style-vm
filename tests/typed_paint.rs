use ml_style_vm::{
    CanonicalTileId, Environment, Feature, GeometryType, Value,
    plan::{PaintColumn, PaintError, PaintScan, PropertyPlan},
    style::{CompiledLayers, Paint},
};
use serde_json::json;

#[path = "support/spatial.rs"]
mod spatial;

#[test]
fn typed_columns_validate_dimensions_and_support_reuse_after_errors() {
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a", "type":"line", "source":"s", "paint":{
            "line-width":["step",["zoom"],1,12,4],
            "line-color":["case",["boolean",["feature-state","selected"],false],"red","blue"]
        }
    }]}));
    assert!(errors.is_empty(), "{errors:?}");
    let plan = layers[0].property_plan([Paint::LineWidth, Paint::LineColor]);
    let env = Environment::at_zoom(11.);
    assert!(matches!(PaintScan::<3>::new(&plan, &env), Err(PaintError::InvalidEndpoints)));
    assert!(matches!(PaintScan::<1>::new(&plan, &Environment::at_zoom(f64::NAN)), Err(PaintError::InvalidEndpoints)));
    let mut scan = PaintScan::<2>::new(&plan, &env).unwrap();
    let f = Feature::default();
    let Value::Object(state) = Value::from_json(&json!({"selected":true})) else { unreachable!() };
    let rows = [(&f, None), (&f, Some(state.as_ref()))];
    let mut widths = [[-1f64; 2]; 2];
    let mut colors = [[[0.; 4]; 2]; 2];
    assert_eq!(scan.write(rows.into_iter(), &mut [PaintColumn::Number(&mut widths)]), Err(PaintError::ShapeMismatch));
    assert_eq!(
        scan.write(rows.into_iter(), &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut colors[..1])]),
        Err(PaintError::ShapeMismatch)
    );
    assert_eq!(widths, [[-1.; 2]; 2]);
    assert_eq!(
        scan.write(rows.into_iter(), &mut [PaintColumn::Color(&mut colors), PaintColumn::Number(&mut widths)]),
        Err(PaintError::TypeMismatch)
    );
    scan.write(rows.into_iter(), &mut [PaintColumn::Number(&mut widths), PaintColumn::Color(&mut colors)]).unwrap();
    assert_eq!(widths, [[1., 4.]; 2]);
    assert_eq!(colors, [[[0., 0., 1., 1.]; 2], [[1., 0., 0., 1.]; 2]]);
}

#[test]
fn spatial_columns_require_a_provider_and_use_the_supplied_row() {
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[{
        "id":"a", "type":"line", "source":"s", "paint":{
            "line-width":["case",["<",["distance",{"type":"Point","coordinates":[0,0]}],1000],7,2]
        }
    }]}));
    assert!(errors.is_empty(), "{errors:?}");
    let plan = PropertyPlan::new([layers[0].paint(Paint::LineWidth)]);
    let f = Feature::default().with_geometry_type(GeometryType::LineString);
    let env = Environment::at_zoom(1.);
    let mut scan = PaintScan::<1>::new(&plan, &env).unwrap();
    let mut out = [[-1f32]];
    assert_eq!(
        scan.write([(&f, None)].into_iter(), &mut [PaintColumn::Number(&mut out)]),
        Err(PaintError::MissingEvaluator)
    );
    assert_eq!(out, [[-1.]]);
    let shape =
        spatial::Shape::new(&f, CanonicalTileId { z: 0, x: 0, y: 0 }, vec![vec![[4096., 4096.], [5000., 4096.]]]);
    scan.write_spatial([(&f, None, shape.row())].into_iter(), &mut [PaintColumn::Number(&mut out)]).unwrap();
    assert_eq!(out, [[7.]]);
}

#[test]
fn ramp_columns_match_scalar_paint_for_mixed_rows_and_both_endpoints() {
    use ml_style_vm::{EvalContext, Properties, TagTable};
    use std::sync::Arc;

    let mut features = vec![Feature::default()];
    for n in [
        Value::Number(f64::NAN),
        Value::Number(f64::INFINITY),
        Value::Number(f64::NEG_INFINITY),
        Value::Number(-0.),
        Value::Number(0.5),
        Value::Number(1f64.next_down()),
        Value::Number(1.),
        Value::Number(1f64.next_up()),
        Value::Number(1.8),
        Value::Number(2.),
        Value::Number(0.25),
        Value::Null,
        Value::from("1"),
    ] {
        let table = Arc::new(TagTable::new(vec!["key".into()], vec![n.clone()], vec![0, 0]));
        features.push(Feature::new(Properties::tags(table, 0..2)).with_id(n));
    }
    let Value::Object(object) = Value::from_json(&json!({"key":0.125})) else { unreachable!() };
    features.push(Feature::new(Properties::Object(object)).with_id(Value::Number(0.125)));
    for input in [json!(["id"]), json!(["get", "key"]), json!(["number", ["get", "key"], 1.5])] {
        for (op, curve) in [
            ("interpolate", json!(["linear"])),
            ("interpolate", json!(["exponential", 1.5])),
            ("interpolate-lab", json!(["linear"])),
            ("interpolate-hcl", json!(["cubic-bezier", 0.1, 0.3, 0.5, 0.9])),
        ] {
            let (layers, errors) = CompiledLayers::compile(&json!({"layers":[{
                "id":"p","type":"fill","source":"s","paint":{
                    "fill-opacity":0.6, "fill-outline-color":"blue",
                    "fill-color":[op,curve,input,0,"rgba(255,0,0,0)",1,"rgba(0,255,0,0.4)",2,"blue"]
                }
            }]}));
            assert!(errors.is_empty(), "{errors:?}");
            let layer = &layers[0];
            let plan = layer.property_plan([Paint::FillOpacity, Paint::FillColor, Paint::FillOutlineColor]);
            let env = Environment::at_zoom(12.);
            let mut scan = PaintScan::<2>::new(&plan, &env).unwrap();
            let mut opacity = vec![[0f64; 2]; features.len()];
            let mut colors = vec![[[0f64; 4]; 2]; features.len()];
            let mut outlines = colors.clone();
            for _ in 0..2 {
                let mut seen = 0;
                let rows = features.iter().map(|f| {
                    seen += 1;
                    (f, None)
                });
                scan.write(
                    rows,
                    &mut [
                        PaintColumn::Number(&mut opacity),
                        PaintColumn::Color(&mut colors),
                        PaintColumn::Color(&mut outlines),
                    ],
                )
                .unwrap();
                assert_eq!(seen, features.len());
                for (i, feature) in features.iter().enumerate() {
                    let expected = layer.paint(Paint::FillColor).evaluate(&EvalContext::new(feature));
                    let rgba = expected.as_color().unwrap().premultiplied_rgba().map(f64::to_bits);
                    assert_eq!(colors[i].map(|c| c.map(f64::to_bits)), [rgba; 2], "{op} {input} row {i}");
                    assert_eq!(opacity[i], [0.6; 2]);
                    assert_eq!(outlines[i], [[0., 0., 1., 1.]; 2]);
                }
                // Alternate an object and a dictionary as the first row on the same scan.
                features.swap(0, 1);
            }
        }
    }
}

#[test]
fn a_second_paint_expression_keeps_its_feature_state() {
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[{
        "id":"p","type":"fill","source":"s","paint":{
            "fill-opacity":["case",["boolean",["feature-state","hover"],false],1,0.25],
            "fill-color":["interpolate",["linear"],["id"],0,"red",2,"blue"]
        }
    }]}));
    assert!(errors.is_empty(), "{errors:?}");
    let plan = layers[0].property_plan([Paint::FillColor, Paint::FillOpacity]);
    let env = Environment::at_zoom(10.);
    let feature = Feature::default().with_id(Value::Number(1.));
    let Value::Object(state) = Value::from_json(&json!({"hover":true})) else { unreachable!() };
    let mut colors = [[[0f32; 4]]; 2];
    let mut opacity = [[0f32]; 2];
    PaintScan::<1>::new(&plan, &env)
        .unwrap()
        .write(
            [(&feature, None), (&feature, Some(state.as_ref()))].into_iter(),
            &mut [PaintColumn::Color(&mut colors), PaintColumn::Number(&mut opacity)],
        )
        .unwrap();
    assert_eq!(colors, [[[0.5, 0., 0.5, 1.]]; 2]);
    assert_eq!(opacity, [[0.25], [1.]]);
}

#[test]
fn ramp_only_checks_the_column_type_and_preserves_repeated_outputs() {
    let (layers, errors) = CompiledLayers::compile(&json!({"layers":[{
        "id":"p","type":"fill","source":"s","paint":{
            "fill-color":["interpolate",["linear"],["id"],0,"red",2,"blue"]
        }
    }]}));
    assert!(errors.is_empty(), "{errors:?}");
    let color = layers[0].paint(Paint::FillColor);
    let env = Environment::at_zoom(10.);
    let feature = Feature::default().with_id(Value::Number(0.5));
    let rows = [(&feature, None)];
    let single = PropertyPlan::new([color]);
    let mut scan = PaintScan::<1>::new(&single, &env).unwrap();
    assert_eq!(scan.write(rows.into_iter(), &mut [PaintColumn::Number(&mut [[0f32]])]), Err(PaintError::TypeMismatch));
    let mut out = [[[0f32; 4]]];
    scan.write(rows.into_iter(), &mut [PaintColumn::Color(&mut out)]).unwrap();
    assert_eq!(out, [[[0.75, 0., 0.25, 1.]]]);
    let repeated = PropertyPlan::new([color, color]);
    let mut a = [[[0f32; 4]]];
    let mut b = a;
    PaintScan::<1>::new(&repeated, &env)
        .unwrap()
        .write(rows.into_iter(), &mut [PaintColumn::Color(&mut a), PaintColumn::Color(&mut b)])
        .unwrap();
    assert_eq!(a, out);
    assert_eq!(b, out);
}
