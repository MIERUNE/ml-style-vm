//! Compare source-local families, ordered filter hits and optional line and fill attributes.
#[path = "../benches/support/mvt.rs"]
mod mvt;
#[cfg(feature = "internal-testing")]
#[path = "worker_tiles/paint.rs"]
mod paint;
#[cfg(feature = "internal-testing")]
#[path = "worker_tiles/state.rs"]
mod state;

use ml_style_vm::{
    Environment, Feature, GeometryType, Properties, Value,
    plan::FilterGroup,
    style::{CompiledLayers, LayerType, Style},
};
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, HashMap},
    env, fs,
    process::Command,
};

const FIXTURE: &str = include_str!("compatibility/worker-tiles.json");

struct Worker {
    layers: CompiledLayers,
    groups: Vec<Option<FilterGroup>>,
}

impl Worker {
    fn new(style: Style) -> Self {
        let layers = style.into_parts().layers;
        let groups = layers.filter_groups();
        Self { layers, groups }
    }

    fn evaluate(&self, tile: &mvt::Input) -> Json {
        use LayerType::{Circle, Fill, FillExtrusion, Heatmap, Line, Symbol};

        let env = Environment::at_zoom(tile.zoom);
        let mut batches = HashMap::new();
        let mut families = BTreeMap::new();
        #[cfg(feature = "internal-testing")]
        let mut columns = BTreeMap::new();
        #[cfg(feature = "internal-testing")]
        let mut order = BTreeMap::new();
        for (layer, group) in self.layers.iter().zip(&self.groups) {
            if layer.source() != Some(&tile.source)
                || !matches!(layer.layer_type(), Circle | Fill | FillExtrusion | Heatmap | Line | Symbol)
            {
                continue;
            }
            let Some(name) = layer.source_layer() else { continue };
            let Some(features) = tile.layers.get(name).filter(|rows| !rows.is_empty()) else { continue };
            let hidden = layer.is_hidden(&env.context());
            let mut hits = Vec::new();
            if !hidden {
                for (i, feature) in features.iter().enumerate() {
                    if layer.filter().is_none_or(|f| f.evaluate(&env.context().with_feature(feature)).is_truthy()) {
                        hits.push(i);
                    }
                }
            }
            // A batch is source-local. Check every shared slot, including hidden members.
            if let Some(group) = group {
                let batch = batches.entry(group.index()).or_insert_with(|| {
                    group.evaluate_many(&env, features, |f| (&f.properties, f.geometry_type.unwrap()))
                });
                assert_eq!(batch.features(group.slot()), hits, "batch {name}/{}", layer.id());
            }
            if hidden {
                continue;
            }
            #[cfg(feature = "internal-testing")]
            if matches!(layer.layer_type(), Line | Fill) && !hits.is_empty() {
                let values = paint::columns(layer, tile.zoom, features, &hits, &[]);
                if !values.is_empty() {
                    order.insert(layer.id(), paint::draw_order(layer, &env, features, &hits));
                    columns.insert(layer.id(), values);
                }
            }
            let (source_layer, ids, rows) =
                families.entry(layer.layout_zoom_group_index()).or_insert_with(|| (name, Vec::new(), hits.clone()));
            assert_eq!(*source_layer, name);
            assert_eq!(*rows, hits, "shared layout {name}/{}", layer.id());
            ids.push(layer.id());
        }
        let mut out = BTreeMap::<_, Vec<Json>>::new();
        for (name, ids, hits) in families.into_values() {
            out.entry(name).or_default().push(json!({"ids":ids, "hits":hits}));
        }
        #[cfg(feature = "internal-testing")]
        return json!({"families":out, "paint":columns, "order":order});
        #[cfg(not(feature = "internal-testing"))]
        json!(out)
    }
}

fn workers(style: Json) -> Vec<(&'static str, Worker)> {
    let style = Style::parse(style).unwrap();
    #[cfg(feature = "archive")]
    {
        let bytes = style.to_archive().unwrap().to_bytes().unwrap();
        let archive = ml_style_vm::archive::Archive::from_bytes(&bytes).unwrap();
        vec![("live", Worker::new(style)), ("archive", Worker::new(Style::from_archive(archive).unwrap()))]
    }
    #[cfg(not(feature = "archive"))]
    vec![("live", Worker::new(style))]
}

fn families(result: &Json) -> &serde_json::Map<String, Json> {
    let groups = if cfg!(feature = "internal-testing") { &result["families"] } else { result };
    groups.as_object().unwrap()
}

fn fixture_expected(case: &Json) -> Json {
    if cfg!(feature = "internal-testing") {
        json!({"families":case["expected"], "paint":case["paint"]})
    } else {
        case["expected"].clone()
    }
}

fn compare(actual: &Json, expected: &Json, label: &str) {
    let a = families(actual);
    let b = families(expected);
    assert!(!b.is_empty(), "no visible GL JS families in {label}");
    assert_eq!(a.len(), b.len(), "{label} source layers");
    for (name, groups) in b {
        let expected = groups.as_array().unwrap();
        let actual = a.get(name).and_then(Json::as_array).unwrap_or_else(|| panic!("{label} missing {name}"));
        assert_eq!(actual.len(), expected.len(), "{label} family count for {name}");
        for (i, (got, want)) in actual.iter().zip(expected).enumerate() {
            assert_eq!(got["ids"], want["ids"], "{label} {name} family {i}");
            let hits = got["hits"].as_array().unwrap();
            let rows = want["hits"].as_array().unwrap();
            let ids = &want["ids"];
            assert_eq!(hits.len(), rows.len(), "{label} {name} {ids} hit count");
            for (pos, (hit, row)) in hits.iter().zip(rows).enumerate() {
                assert_eq!(hit, row, "{label} {name} {ids} hit {pos}");
            }
        }
    }
    #[cfg(feature = "internal-testing")]
    paint::compare(&actual["paint"], &expected["paint"], label);
}

fn fixture_feature(row: &Json, kind: GeometryType) -> Feature {
    let Value::Object(props) = Value::from_json(&row["properties"]) else { unreachable!() };
    let mut feature = Feature::new(Properties::Object(props)).with_geometry_type(kind);
    feature.id = row.get("id").map(Value::from_json);
    feature
}

#[test]
fn shared_layouts_and_ordered_hits() {
    let case: Json = serde_json::from_str(FIXTURE).unwrap();
    let mut tile = mvt::Input {
        source: case["source"].as_str().unwrap().into(),
        zoom: case["zoom"].as_f64().unwrap(),
        layers: BTreeMap::new(),
    };
    for (name, rows) in case["features"].as_object().unwrap() {
        let features = rows
            .as_array()
            .unwrap()
            .iter()
            .map(|row| {
                let kind = GeometryType::from_mvt(row["type"].as_u64().unwrap() as u32).unwrap();
                fixture_feature(row, kind)
            })
            .collect();
        tile.layers.insert(name.clone(), features);
    }
    for (mode, worker) in workers(case["style"].clone()) {
        compare(&worker.evaluate(&tile), &fixture_expected(&case), mode);
    }
}

fn oracle(mode: &str, args: impl IntoIterator<Item = impl AsRef<std::ffi::OsStr>>) -> Vec<Json> {
    let mut command = Command::new("node");
    command.arg("scripts/worker-tiles.mjs");
    if cfg!(feature = "internal-testing") {
        command.arg(mode);
    }
    let output = command.args(args).output().unwrap();
    assert!(output.status.success(), "GL JS failed: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect()
}

#[test]
fn gl_js_worker_tiles() {
    let Some(paths) = env::var_os("ML_WORKER_TILES") else { return };
    let files: Vec<_> = env::split_paths(&paths).collect();
    let style = env::var_os("ML_WORKER_STYLE").expect("Set ML_WORKER_STYLE to a local style.json");
    let source = env::var("ML_WORKER_SOURCE").unwrap_or_else(|_| "openmaptiles".into());
    let zoom = env::var("ML_WORKER_ZOOM").unwrap_or_else(|_| "14".into());
    let fixture: Json = serde_json::from_str(FIXTURE).unwrap();
    assert_eq!(oracle("--line-paint", ["--fixture"]), [fixture_expected(&fixture)]);
    let args = [style.as_os_str(), source.as_ref(), zoom.as_ref()];
    let expected = oracle("--buckets", args.into_iter().chain(files.iter().map(|file| file.as_os_str())));
    assert_eq!(expected.len(), files.len());
    let workers = workers(serde_json::from_slice(&fs::read(style).unwrap()).unwrap());
    let mut counts = [0; 4];
    for (path, reference) in files.iter().zip(&expected) {
        let bytes = fs::read(path).unwrap();
        let tile = mvt::Input::decode(&bytes, source.clone(), zoom.parse().unwrap());
        for (mode, worker) in &workers {
            let label = format!("{} {mode}", path.display());
            let output = worker.evaluate(&tile);
            compare(&output, reference, &label);
            #[cfg(feature = "internal-testing")]
            paint::check_order(&output["order"], &reference["ranges"], &label);
        }
        let families = families(reference).values().flat_map(|list| list.as_array().unwrap());
        counts = families.fold(counts, |[groups, layers, hits, pairs], family| {
            let n = family["ids"].as_array().unwrap().len();
            let m = family["hits"].as_array().unwrap().len();
            [groups + 1, layers + n, hits + m, pairs + m * n]
        });
    }
    let [groups, layers, hits, pairs] = counts;
    assert!(hits > 0, "the selected tiles produced no matched features");
    println!("worker_tiles: tiles={} families={groups} layers={layers} hits={hits} layer_hits={pairs}", files.len());
    #[cfg(feature = "internal-testing")]
    paint::report(&expected);
}
