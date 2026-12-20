//! Only the fields used by the evaluator. Geometry commands are skipped.
use ml_style_vm::GeometryType;
use ml_style_vm::{Feature, Properties, TagTable, Value};
use prost::Message;
use std::{collections::BTreeMap, sync::Arc};

#[derive(Message)]
struct Tile {
    #[prost(message, repeated, tag = "3")]
    layers: Vec<Layer>,
}

#[derive(Message)]
struct Layer {
    #[prost(string, required, tag = "1")]
    name: String,
    #[prost(message, repeated, tag = "2")]
    features: Vec<Row>,
    #[prost(string, repeated, tag = "3")]
    keys: Vec<String>,
    #[prost(message, repeated, tag = "4")]
    values: Vec<Attribute>,
}

#[derive(Message)]
struct Row {
    #[prost(uint64, optional, tag = "1")]
    id: Option<u64>,
    #[prost(uint32, repeated, packed = "true", tag = "2")]
    tags: Vec<u32>,
    #[prost(uint32, tag = "3")]
    kind: u32,
}

#[derive(Message)]
struct Attribute {
    #[prost(oneof = "Scalar", tags = "1, 2, 3, 4, 5, 6, 7")]
    scalar: Option<Scalar>,
}

#[derive(prost::Oneof)]
enum Scalar {
    #[prost(string, tag = "1")]
    String(String),
    #[prost(float, tag = "2")]
    Float(f32),
    #[prost(double, tag = "3")]
    Double(f64),
    #[prost(int64, tag = "4")]
    Int(i64),
    #[prost(uint64, tag = "5")]
    Uint(u64),
    #[prost(sint64, tag = "6")]
    Sint(i64),
    #[prost(bool, tag = "7")]
    Bool(bool),
}

impl From<Attribute> for Value {
    fn from(value: Attribute) -> Self {
        match value.scalar.expect("MVT value missing its scalar") {
            Scalar::String(s) => Value::from(s),
            Scalar::Float(x) => Value::Number(x.into()),
            Scalar::Double(x) => Value::Number(x),
            Scalar::Int(x) | Scalar::Sint(x) => Value::Number(x as f64),
            Scalar::Uint(x) => Value::Number(x as f64),
            Scalar::Bool(b) => Value::Bool(b),
        }
    }
}

pub struct Input {
    pub source: String,
    pub zoom: f64,
    pub layers: BTreeMap<String, Vec<Feature>>,
}

impl Input {
    pub fn decode(bytes: &[u8], source: String, zoom: f64) -> Self {
        Self::decode_timed(bytes, source, zoom, || {})
    }

    pub fn decode_timed(bytes: &[u8], source: String, zoom: f64, decoded: impl FnOnce()) -> Self {
        assert!(zoom.is_finite() && zoom >= 0. && !source.is_empty(), "Expected --mvt ZOOM SOURCE TILE");
        let tile = Tile::decode(bytes).expect("Expected an uncompressed MVT");
        decoded();
        let mut layers = BTreeMap::new();
        for layer in tile.layers {
            let keys: Vec<_> = layer.keys.into_iter().map(Into::into).collect();
            let values: Vec<_> = layer.values.into_iter().map(Value::from).collect();
            let mut indices = Vec::new();
            for f in &layer.features {
                let (pairs, remainder) = f.tags.as_chunks::<2>();
                assert!(
                    remainder.is_empty()
                        && pairs
                            .iter()
                            .all(|pair| (pair[0] as usize) < keys.len() && (pair[1] as usize) < values.len()),
                    "Invalid MVT tags in {}",
                    layer.name
                );
                indices.extend_from_slice(&f.tags);
            }
            let table = Arc::new(TagTable::new(keys, values, indices));
            let mut end = 0u32;
            let features = layer
                .features
                .into_iter()
                .map(|f| {
                    let start = end;
                    end = end.checked_add(f.tags.len().try_into().unwrap()).unwrap();
                    let kind = GeometryType::from_mvt(f.kind).unwrap_or(GeometryType::Unknown);
                    {
                        let mut input = Feature::new(Properties::tags(table.clone(), start..end));
                        input.id = f.id.map(|id| Value::Number(id as f64));
                        input.geometry_type = Some(kind);
                        input
                    }
                })
                .collect();
            assert!(layers.insert(layer.name, features).is_none(), "Duplicate MVT layer name");
        }
        assert!(!layers.is_empty(), "No layers in MVT");
        Self { source, zoom, layers }
    }
}
