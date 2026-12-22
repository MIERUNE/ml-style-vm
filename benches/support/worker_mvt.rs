//! Index the packed geometry fields while decoding VM inputs. The host can
//! open just that field with VectorTileFeature and keep lazy coordinate reads.
use super::mvt::{Attribute, Input, Row, features};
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

pub fn decode(bytes: &[u8], selected: &BTreeMap<&str, usize>, mut index: impl FnMut(usize, u32, &[[u32; 3]])) -> Input {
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
        // The geometry-only adapter accepts constant line layouts. Clip
        // attributes also affect vertices even for those layouts.
        assert!(
            !layer.keys.iter().any(|k| matches!(k.as_str(), "geojsonvt_clip_start" | "geojsonvt_clip_end")),
            "Line clipping requires feature properties in GL JS"
        );
        assert!(layer.extent > 0);
        let (rows, spans): (Vec<_>, Vec<_>) = records.into_iter().map(|(bytes, end)| row(bytes, end)).unzip();
        let features = features(&layer.name, layer.keys, layer.values, rows);
        assert!(layers.insert(layer.name, features).is_none(), "Duplicate MVT layer name");
        index(slot, layer.extent, &spans);
    }
    assert!(found_layer, "No layers in MVT");
    Input { source: "openmaptiles".into(), zoom: 14., layers }
}
