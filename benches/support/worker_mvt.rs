//! Index the packed geometry fields while decoding VM inputs. The host can
//! open just that field with VectorTileFeature and keep lazy coordinate reads.
use super::mvt::{Attribute, Input, Row, features};
use ml_style_vm::{Feature, Properties, PropertyRef, Value};
use prost::{
    Message, decode_length_delimiter,
    encoding::{DecodeContext, WireType, decode_key, skip_field},
};
use std::collections::BTreeMap;

#[derive(Message)]
struct Layer {
    #[prost(string, required, tag = "1")]
    name: String,
    #[prost(string, repeated, tag = "3")]
    keys: Vec<String>,
    #[prost(message, repeated, tag = "4")]
    values: Vec<Attribute>,
    #[prost(uint32, tag = "5", default = "4096")]
    extent: u32,
}

fn message<'a>(input: &mut &'a [u8], wire: WireType) -> &'a [u8] {
    assert_eq!(wire, WireType::LengthDelimited);
    let len = decode_length_delimiter(&mut *input).unwrap();
    input.split_off(..len).expect("Truncated MVT message")
}

fn row(mut input: &[u8], end: usize) -> (Row, [u32; 3]) {
    let mut row = Row::default();
    let mut span = None;
    while !input.is_empty() {
        let offset = end - input.len();
        let (tag, wire) = decode_key(&mut input).unwrap();
        if tag == 4 {
            // Retain the key and length for the public VectorTileFeature
            // constructor. Like that reader, use the last packed field.
            message(&mut input, wire);
            span = Some((offset, end - input.len()));
        } else {
            row.merge_field(tag, wire, &mut input, DecodeContext::default()).unwrap();
        }
    }
    let (lo, hi) = span.expect("Missing MVT geometry");
    let kind = row.kind;
    (row, [lo.try_into().unwrap(), hi.try_into().unwrap(), kind])
}

// Transfer a source layer's dictionary once. The JS adapter reconstructs
// properties only for rows that survive selection. Keep numbers in f64
// so non-finite MVT values and signed zero survive the boundary.
#[derive(Default)]
pub struct Attributes {
    pub dictionary: Vec<u8>,
    pub numbers: Vec<f64>,
    pub tags: Vec<u32>,
}

fn tags(feature: &Feature) -> &ml_style_vm::TagRange {
    let Properties::Tags(tags) = &feature.properties else { unreachable!() };
    tags
}

pub fn attributes(rows: &[Feature], dynamic: bool) -> Attributes {
    let Some(first) = rows.first() else { return Attributes::default() };
    let table = tags(first).table();
    if !dynamic && !table.keys().any(|key| matches!(key, "geojsonvt_clip_start" | "geojsonvt_clip_end")) {
        return Attributes::default();
    }
    let mut numbers = Vec::with_capacity(rows.len() + table.values().len());
    // MVT values are scalars. Null marks a number in the parallel array.
    let values: Vec<_> = table
        .values()
        .map(|v| match v {
            PropertyRef::Number(n) => {
                numbers.push(n);
                serde_json::Value::Null
            }
            _ => v.to_value().to_json(),
        })
        .collect();
    let dictionary = serde_json::to_vec(&(table.keys().collect::<Vec<_>>(), values)).unwrap();
    // Absolute offsets into the same word array, followed by key/value pairs.
    let mut words = vec![0; rows.len() + 1];
    words[0] = words.len().try_into().unwrap();
    for (i, row) in rows.iter().enumerate() {
        numbers.push(row.id.as_ref().and_then(Value::as_f64).unwrap_or(f64::NAN));
        for (key, value) in tags(row).pairs() {
            words.extend([key, value]);
        }
        words[i + 1] = words.len().try_into().unwrap();
    }
    Attributes { dictionary, numbers, tags: words }
}

pub fn decode(
    bytes: &[u8],
    selected: &BTreeMap<&str, usize>,
    mut index: impl FnMut(usize, u32, &[[u32; 3]], &[Feature]),
) -> Input {
    let mut tile = bytes;
    let mut layers = BTreeMap::new();
    let mut found_layer = false;
    'tiles: while !tile.is_empty() {
        let (tag, wire) = decode_key(&mut tile).unwrap();
        if tag != 3 {
            skip_field(wire, tag, &mut tile, DecodeContext::default()).unwrap();
            continue;
        }
        found_layer = true;
        let mut input = message(&mut tile, wire);
        let end = bytes.len() - tile.len();
        let mut layer = Layer::default();
        let mut records = Vec::new();
        // Features may precede the layer name. Borrow each record and
        // remember its absolute end to index geometry without copying.
        while !input.is_empty() {
            let (tag, wire) = decode_key(&mut input).unwrap();
            if tag == 2 {
                let record = message(&mut input, wire);
                records.push((record, end - input.len()));
            } else {
                layer.merge_field(tag, wire, &mut input, DecodeContext::default()).unwrap();
                if tag == 1 && !selected.contains_key(layer.name.as_str()) {
                    continue 'tiles;
                }
            }
        }
        let slot = selected[layer.name.as_str()];
        assert!(layer.extent > 0);
        let (rows, spans): (Vec<_>, Vec<_>) = records.into_iter().map(|(bytes, end)| row(bytes, end)).unzip();
        let features = features(&layer.name, layer.keys, layer.values, rows);
        index(slot, layer.extent, &spans, &features);
        assert!(layers.insert(layer.name, features).is_none(), "Duplicate MVT layer name");
    }
    assert!(found_layer, "No layers in MVT");
    Input { source: "openmaptiles".into(), zoom: 14., layers }
}
