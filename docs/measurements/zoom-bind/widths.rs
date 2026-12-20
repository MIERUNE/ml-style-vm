use prost::Message;
#[derive(Message)]
struct Tile {
    #[prost(message, repeated, tag = "3")]
    layers: Vec<Layer>,
}
#[derive(Message)]
struct Layer {
    #[prost(string, required, tag = "1")]
    name: String,
    #[prost(string, repeated, tag = "3")]
    keys: Vec<String>,
}
fn main() {
    let mut widths = std::collections::BTreeMap::<_, Vec<_>>::new();
    for path in std::env::args().skip(1) {
        for l in Tile::decode(&std::fs::read(path).unwrap()[..]).unwrap().layers {
            widths.entry(l.name).or_default().push(l.keys.len());
        }
    }
    println!("layer,count,median,max,at_least_64");
    for (layer, mut w) in widths {
        w.sort();
        println!(
            "{layer},{},{},{},{}",
            w.len(),
            w[w.len() / 2],
            w.last().unwrap(),
            w.iter().filter(|&&n| n >= 64).count()
        );
    }
}
