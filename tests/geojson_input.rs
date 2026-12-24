use ml_style_vm::GeometryType;
use ml_style_vm::{CanonicalTileId, EvalContext, Feature, Value, compile_expression};
use serde_json::json;

#[path = "support/project.rs"]
mod project;

// Test host for fixtures that have not already been clipped or simplified.
fn project(g: &serde_json::Value) -> Option<Shape> {
    use serde_json::Value as Json;
    let point = |p: &Json| {
        let coords = p.as_array()?;
        if !coords.iter().all(Json::is_number) {
            return None;
        }
        let lat = coords.get(1)?.as_f64()?;
        if lat.abs() >= 90. {
            return None;
        }
        let xy = project::tile_point(TILE, coords[0].as_f64()?, lat);
        xy.iter().all(|v| v.is_finite()).then_some(xy)
    };
    let line = |v: &Json| v.as_array()?.iter().map(point).collect::<Option<Vec<_>>>();
    let lines = |v: &Json| v.as_array()?.iter().map(line).collect::<Option<Vec<_>>>();
    let c = &g["coordinates"];
    let (kind, paths) = match g["type"].as_str()? {
        "Point" => (GeometryType::Point, vec![vec![point(c)?]]),
        "MultiPoint" => (GeometryType::Point, line(c)?.into_iter().map(|p| vec![p]).collect()),
        "LineString" => (GeometryType::LineString, vec![line(c)?]),
        "MultiLineString" => (GeometryType::LineString, lines(c)?),
        "Polygon" => (GeometryType::Polygon, lines(c)?),
        "MultiPolygon" => {
            let mut paths = Vec::new();
            for polygon in c.as_array()? {
                let rings = lines(polygon)?;
                if rings.is_empty() {
                    return None;
                }
                paths.extend(rings);
            }
            (GeometryType::Polygon, paths)
        }
        _ => return None,
    };
    if paths.is_empty() || paths.iter().any(Vec::is_empty) {
        return None;
    }
    Some(Shape { kind: Some(kind), tile: TILE, paths })
}

const TILE: CanonicalTileId = CanonicalTileId { z: 1, x: 1, y: 1 };

#[test]
fn geographic_and_tile_features_match_for_spatial_predicates() {
    let point = json!({"type":"Point","coordinates":[90.,0.,75.]});
    let from_geojson = project(&point).unwrap();
    let feature = Feature::default().with_id(Value::Number(7.)).with_geometry_type(GeometryType::Point);
    let from_tile = Shape::new(&feature, TILE, vec![vec![[4096., 0.]]]);
    assert_eq!(from_geojson.paths, from_tile.paths);
    let ctx = EvalContext::new(&feature);
    assert_eq!(feature.id.as_ref().and_then(Value::as_f64), Some(7.));
    let within = compile_expression(
        &json!(["within",{"type":"Polygon","coordinates":[[[88,-2],[92,-2],[92,2],[88,2],[88,-2]]]}]),
        &json!({"type":"boolean"}),
        None,
    )
    .unwrap();
    let distance = compile_expression(&json!(["distance", point]), &json!({"type":"number"}), None).unwrap();
    for f in [&from_geojson, &from_tile] {
        assert!(within.try_evaluate_spatial(&ctx, &f.row()).unwrap().is_truthy());
        assert_eq!(distance.try_evaluate_spatial(&ctx, &f.row()).unwrap().as_f64(), Some(0.));
        let other = Shape::new(&feature, CanonicalTileId { z: 1, x: 0, y: 1 }, f.paths.clone());
        assert!(!within.evaluate_spatial(&ctx, &other.row()).is_truthy());
        assert!(within.evaluate_spatial(&ctx, &f.row()).is_truthy());
    }
}

#[test]
fn projection_preserves_tile_parts_and_buffered_vertices() {
    let line = json!([[-90, 0], [0, 0], [90, 0]]);
    let ring = json!([[0, 0], [90, 0], [90, 45], [0, 0]]);
    for (kind, coords, base, parts) in [
        ("Point", json!([-90, 0]), GeometryType::Point, 1),
        ("MultiPoint", line.clone(), GeometryType::Point, 3),
        ("LineString", line.clone(), GeometryType::LineString, 1),
        ("MultiLineString", json!([line, line]), GeometryType::LineString, 2),
        ("Polygon", json!([ring]), GeometryType::Polygon, 1),
        ("MultiPolygon", json!([[ring, ring], [ring]]), GeometryType::Polygon, 3),
    ] {
        let f = project(&json!({"type":kind,"coordinates":coords})).unwrap();
        assert_eq!(f.kind, Some(base));
        let g = &f.paths;
        assert_eq!(g.len(), parts);
        if base == GeometryType::Polygon {
            assert_eq!(g[0][2], [4096., -2298.]);
        } else {
            assert_eq!(g[0][0], [-4096., 0.]);
        }
    }
}

#[test]
fn invalid_input_never_becomes_an_empty_match() {
    for g in [
        json!({"type":"Point","coordinates":[0,90]}),
        json!({"type":"MultiPoint","coordinates":[]}),
        json!({"type":"LineString","coordinates":[[0,0],[0]]}),
        json!({"type":"MultiPolygon","coordinates":[[]]}),
        json!({"type":"GeometryCollection","geometries":[]}),
        json!(null),
    ] {
        assert!(project(&g).is_none());
    }
}

#[test]
fn distance_flattens_multipart_feature_lines_like_maplibre() {
    // MapLibre flattens the feature's lines before measuring distance. The
    // point lies on the connecting segment, outside both original lines.
    let lines = json!({"type":"MultiLineString","coordinates":[[[45,0],[67.5,0]],[[112.5,0],[135,0]]]});
    let shape = project(&lines).unwrap();
    let feature = Feature::default().with_geometry_type(shape.kind.unwrap());
    let distance = compile_expression(
        &json!(["distance", {"type":"Point","coordinates":[90,0]}]),
        &json!({"type":"number"}),
        None,
    )
    .unwrap();
    assert_eq!(distance.try_evaluate_spatial(&EvalContext::new(&feature), &shape.row()).unwrap().as_f64(), Some(0.));
}

#[path = "support/spatial.rs"]
mod spatial;
use spatial::Shape;
