//! Shared input for the timing runner and the independent scalar checks.
use ml_style_vm::{
    Feature, GeometryType, Properties, TagTable, Value,
    style::{CompiledLayers, Paint},
};
use serde_json::json;
use std::sync::Arc;

pub const PAINT: [Paint; 2] = [Paint::LineWidth, Paint::LineColor];
pub const LEN: u32 = 512;
pub const Z: f64 = 12.25;

pub struct Tiles {
    pub layers: CompiledLayers,
    pub a: Vec<Feature>,
    pub b: Vec<Feature>,
}

pub fn parts(f: &Feature) -> (&Properties, GeometryType) {
    (&f.properties, GeometryType::LineString)
}

impl Tiles {
    pub fn new(distinct: bool) -> Self {
        let layers: Vec<_> = (0..10).map(|i| json!({
            "id":format!("layer-{i}"),"type":"line","source":"s","source-layer":"roads",
            "minzoom": if i == 9 {13} else {0},
            "filter":["all",["!=",["get","label"],format!("name-{i}")],
                ["<=",["number",["get","rank"]],["step",["zoom"],i,13,i+1]]],
            "paint":{
                "line-width":["step",["zoom"],["number",["get","rank"]],13,["+",2,["number",["get","rank"]]]],
                "line-color":["case",["all",["==",["get","label"],"name-0"],["<",["number",["get","rank"]],5]],"red","blue"]
            }
        })).collect();
        let (layers, issues) = CompiledLayers::compile(&json!({"layers":layers}));
        assert!(issues.is_empty(), "{issues:?}");
        let tile = |reverse| {
            // The same value ID refers to different data on B. Reusing a stale
            // dictionary corrupts both the filter lists and the paint values.
            let labels = if distinct { LEN } else { 8 };
            let mut values: Vec<_> =
                (0..8).map(|i| Value::Number(if reverse { 7. - i as f64 } else { i as f64 })).collect();
            values
                .extend((0..labels).map(|i| Value::from(format!("name-{}", if reverse { labels - i - 1 } else { i }))));
            let tags = (0..LEN).flat_map(|i| [0, i % 8, 1, 8 + i % labels]).collect();
            let table = Arc::new(TagTable::new(vec!["rank".into(), "label".into()], values, tags));
            (0..LEN)
                .map(|i| {
                    Feature::new(Properties::tags(table.clone(), 4 * i..4 * i + 4))
                        .with_geometry_type(GeometryType::LineString)
                })
                .collect()
        };
        Self { layers, a: tile(false), b: tile(true) }
    }
}
