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
