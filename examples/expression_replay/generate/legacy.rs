//! Legacy layer filters and stop-based property functions with fixed evaluation contexts.
use super::Generator;
use proptest::prelude::*;
use proptest::strategy::ValueTree;
use proptest::test_runner::{Config, RngAlgorithm, TestRng, TestRunner};
use serde_json::{Value as Json, json};

fn runner(seed: u64) -> TestRunner {
    let mut seed_bytes = [0u8; 32];
    seed_bytes[..8].copy_from_slice(&seed.to_le_bytes());
    // Use a different stream than the extended generators for the same seed.
    seed_bytes[8] = 0x1e;
    TestRunner::new_with_rng(Config::default(), TestRng::from_seed(RngAlgorithm::ChaCha, &seed_bytes))
}

// Present, null and missing properties and IDs, inherited JS names and all three geometry types.
fn filter_features() -> Vec<Json> {
    vec![
        json!({"type": 1, "id": 1, "properties": {"a": 1, "b": "1", "n": 0, "s": "a", "nul": null, "constructor": "own"}}),
        json!({"type": 2, "id": "two", "properties": {"a": "1", "b": true, "n": -0.0, "s": "", "toString": 5}}),
        json!({"type": 3, "properties": {}}),
        json!({"type": 1, "id": null, "properties": {"a": null, "b": false, "n": 1.5, "$type": "Point", "id": 1}}),
        json!({"type": 2, "id": 0, "properties": {"a": true, "s": "Point", "__proto__": 1, "hasOwnProperty": null}}),
        json!({"type": 3, "id": 1.5, "properties": {"a": 0, "n": "0", "s": "LineString"}}),
    ]
}

const FILTER_KEYS: &[&str] = &[
    "a",
    "b",
    "n",
    "s",
    "nul",
    "missing",
    "$type",
    "$id",
    "id",
    "",
    "__proto__",
    "constructor",
    "toString",
    "hasOwnProperty",
];

fn filter_value() -> impl Strategy<Value = Json> {
    prop_oneof![
        Just(json!(0)),
        Just(json!(-0.0)),
        Just(json!(1)),
        Just(json!(1.5)),
        Just(json!(-1)),
        Just(json!("1")),
        Just(json!("0")),
        Just(json!("a")),
        Just(json!("")),
        Just(json!("two")),
        Just(json!(true)),
        Just(json!(false)),
        Just(Json::Null),
        Just(json!("Point")),
        Just(json!("LineString")),
        Just(json!("Polygon")),
        Just(json!("Unknown")),
        Just(json!("constructor")),
        Just(json!([1])),
        Just(json!({"a": 1})),
    ]
}

fn filter_key() -> impl Strategy<Value = Json> {
    prop_oneof![
        12 => prop::sample::select(FILTER_KEYS).prop_map(|k| json!(k)),
        1 => Just(json!(1)),
        1 => Just(Json::Null),
    ]
}

fn filter_leaf() -> impl Strategy<Value = Json> {
    let comparison = prop::sample::select(&["==", "!=", "<", ">", "<=", ">="][..]);
    let set = || prop::sample::select(&["in", "!in"][..]);
    let has = prop::sample::select(&["has", "!has"][..]);
    prop_oneof![
        8 => (comparison, filter_key(), filter_value()).prop_map(|(op, k, v)| json!([op, k, v])),
        5 => (set(), filter_key(), prop::collection::vec(filter_value(), 0..5)).prop_map(|(op, k, values)| {
            let mut f = vec![json!(op), k];
            f.extend(values);
            Json::Array(f)
        }),
        // More than 200 values of one type use a sorted binary search in GL JS.
        1 => (set(), filter_key(), 0..3u8, prop::collection::vec(prop_oneof![Just(json!(0)), Just(json!(1)), Just(json!(-1))], 0..3))
            .prop_map(|(op, k, kind, extra)| {
                let mut f = vec![json!(op), k];
                for i in (0..203).rev() {
                    f.push(match kind {
                        0 => json!(i - 100),
                        1 => json!(format!("v{i}")),
                        _ => json!(f64::from(i) / 4.),
                    });
                }
                f.extend(extra);
                Json::Array(f)
            }),
        4 => (has, filter_key()).prop_map(|(op, k)| json!([op, k])),
        // Malformed arity and operand types.
        2 => prop_oneof![
            Just(json!(["=="])),
            filter_key().prop_map(|k| json!(["==", k])),
            (filter_key(), filter_value(), filter_value()).prop_map(|(k, a, b)| json!(["==", k, a, b])),
            filter_key().prop_map(|k| json!(["<", k])),
            Just(json!(["has"])),
            Just(json!(["!has"])),
            (filter_key(), filter_value()).prop_map(|(k, v)| json!(["has", k, v])),
            Just(json!(["in"])),
            Just(json!(["!in"])),
            filter_value().prop_map(|v| json!(["unknown-op", "a", v])),
            Just(json!([])),
            Just(json!([1, "a"])),
        ],
        // Neutral and expression nodes decide the syntax of the whole tree.
        1 => prop_oneof![
            any::<bool>().prop_map(Json::Bool),
            (prop::sample::select(FILTER_KEYS), filter_value()).prop_map(|(k, v)| json!(["==", ["get", k], v])),
            Just(json!(["==", ["geometry-type"], "Point"])),
            Just(json!(["!", ["has", "a"]])),
            Just(json!(["in", ["get", "s"], ["literal", ["a", "Point"]]])),
            Just(json!(["in", 1, ["literal", [1]]])),
        ],
    ]
}

fn filter() -> impl Strategy<Value = Json> {
    let tree = filter_leaf().prop_recursive(3, 16, 4, |inner| {
        (prop::sample::select(&["all", "any", "none"][..]), prop::collection::vec(inner, 0..4)).prop_map(
            |(op, args)| {
                let mut f = vec![json!(op)];
                f.extend(args);
                Json::Array(f)
            },
        )
    });
    prop_oneof![
        30 => tree,
        1 => prop_oneof![Just(Json::Null), Just(json!("a")), Just(json!(1)), Just(json!({}))],
    ]
}

/// A property, valid stop outputs, and outputs that validation should reject.
#[derive(Debug)]
struct Property {
    layer: &'static str,
    path: &'static str,
    color: bool,
    valid: &'static [&'static str],
    invalid: &'static [&'static str],
}

const fn property(
    layer: &'static str,
    path: &'static str,
    valid: &'static [&'static str],
    invalid: &'static [&'static str],
) -> Property {
    Property { layer, path, color: false, valid, invalid }
}

const fn color(layer: &'static str, path: &'static str, valid: &'static [&'static str]) -> Property {
    Property { layer, path, color: true, valid, invalid: &["\"not-a-color\"", "3"] }
}

// Outputs are JSON text so that the table stays readable.
const PROPERTIES: &[Property] = &[
    property("circle", "paint.circle-radius", &["0", "1", "2.5", "10"], &["-1", "\"5\"", "null", "true"]),
    property("circle", "paint.circle-opacity", &["0", "0.5", "1"], &["2", "\"0.5\""]),
    color(
        "fill",
        "paint.fill-color",
        &["\"red\"", "\"#00ff0080\"", "\"rgba(0,0,255,0.5)\"", "\"hsl(120,100%,50%)\"", "\"transparent\""],
    ),
    color("fill", "paint.fill-outline-color", &["\"red\"", "\"#0000ff\"", "\"rgba(255,0,0,0.25)\""]),
    color("symbol", "paint.text-color", &["\"black\"", "\"#ffffff80\"", "\"hsla(0,100%,50%,0.5)\""]),
    color("line", "paint.line-gradient", &["\"red\"", "\"blue\""]),
    property("fill", "paint.fill-antialias", &["true", "false"], &["1"]),
    property("circle", "paint.circle-translate", &["[0,0]", "[1,-1]", "[5,2.5]"], &["[1]", "[\"a\",1]"]),
    property("line", "paint.line-dasharray", &["[1,2]", "[3]", "[0,0]", "[2,1,0.5]"], &["[]", "[-1]"]),
    property("symbol", "layout.text-field", &["\"name\"", "\"{q}\"", "\"\"", "\"東京\""], &["5", "true"]),
    property("symbol", "layout.icon-image", &["\"pin\"", "\"{q}-icon\"", "\"\""], &["7"]),
    property("symbol", "layout.text-size", &["12", "16", "24.5", "0"], &["\"big\""]),
    property("symbol", "layout.text-font", &["[\"Open Sans Regular\"]", "[\"A\",\"B\"]"], &["[]", "\"A\""]),
    property("symbol", "layout.text-offset", &["[0,0]", "[1,2]", "[-1,0.5]"], &["[1,2,3]"]),
    property("symbol", "layout.icon-padding", &["2", "[1,2]", "[1,2,3,4]", "[0]"], &["\"x\"", "[1,2,3,4,5]"]),
    property("symbol", "layout.symbol-sort-key", &["0", "1", "-5", "2.5"], &["\"1\""]),
    property("symbol", "layout.text-anchor", &["\"center\"", "\"top-left\"", "\"bottom\""], &["\"middle\""]),
    property("symbol", "layout.symbol-placement", &["\"point\"", "\"line\""], &["\"curve\""]),
    property("line", "layout.line-cap", &["\"butt\"", "\"round\"", "\"square\""], &["\"bogus\"", "1"]),
    property("line", "layout.visibility", &["\"visible\"", "\"none\""], &["\"hidden\""]),
    property("raster", "paint.raster-opacity", &["0", "0.25", "1"], &["\"1\""]),
];

/// Capabilities from the bundled reference: property functions, zoom functions and interpolation.
fn capabilities(prop: &Property) -> (bool, bool, bool) {
    static REFERENCE: std::sync::LazyLock<Json> = std::sync::LazyLock::new(|| {
        serde_json::from_str(include_str!("../../../reference/v8.json")).expect("bundled reference")
    });
    let (section, name) = prop.path.split_once('.').unwrap();
    let spec = &REFERENCE[format!("{section}_{}", prop.layer)][name];
    let data = matches!(spec["property-type"].as_str(), Some("data-driven" | "cross-faded-data-driven"));
    let zoom = spec["expression"]["parameters"].as_array().is_some_and(|p| p.contains(&json!("zoom")));
    (data, zoom, spec["expression"]["interpolated"] == true)
}

// Feature property keys read by property functions, including inherited JS names.
const FUNCTION_KEYS: &[&str] = &["p", "q", "c", "b", "e", "arr", "nul", "missing", "constructor", "toString"];

fn function_features() -> Vec<Json> {
    vec![
        json!({"type": 1, "id": 1, "properties": {"p": 2, "q": "road", "c": "red", "b": true, "e": "toString", "arr": [1, 2], "nul": null}}),
        json!({"type": 2, "id": "two", "properties": {"p": 7.5, "q": "rail", "c": "#00ff0080", "b": false, "e": "round", "constructor": "own"}}),
        json!({"type": 3, "properties": {"p": "5", "q": 5, "c": "bogus", "b": "true", "e": "constructor", "arr": "1,2"}}),
        json!({"type": 1, "properties": {"p": 0, "q": true, "c": "rgba(0,0,255,0.5)", "b": 1, "arr": [0.5]}}),
        json!({"type": 2, "properties": {"p": -1, "q": "", "c": "hsl(120,100%,50%)", "nul": null}}),
        json!({"type": 3, "properties": {}}),
    ]
}

// Includes stop boundaries and fractional zooms between them.
const ZOOMS: &[f64] = &[0.0, 1.0, 2.5, 3.75, 5.0, 10.0, 22.0];
const ZOOM_STOPS: &[f64] = &[0.0, 1.0, 2.5, 5.0, 10.0, 15.0, 22.0];
const NUMBER_INPUTS: &[f64] = &[-1.0, 0.0, 1.0, 2.0, 5.0, 7.5, 10.0];
// Categorical number keys must be integers.
const INTEGER_INPUTS: &[f64] = &[-1.0, 0.0, 1.0, 2.0, 5.0, 10.0];

fn number_input() -> impl Strategy<Value = Json> {
    prop::sample::select(NUMBER_INPUTS).prop_map(|n| json!(n))
}

fn any_input() -> impl Strategy<Value = Json> {
    prop_oneof![
        3 => prop::sample::select(INTEGER_INPUTS).prop_map(|n| json!(n)),
        3 => prop::sample::select(&["road", "rail", "", "5", "true", "constructor"][..]).prop_map(|s| json!(s)),
        2 => any::<bool>().prop_map(Json::Bool),
        1 => prop_oneof![Just(Json::Null), Just(json!(7.5))],
    ]
}

fn output(prop: &'static Property) -> impl Strategy<Value = Json> {
    let parse = |text: &str| serde_json::from_str::<Json>(text).unwrap();
    prop_oneof![
        24 => prop::sample::select(prop.valid).prop_map(parse),
        1 => prop::sample::select(prop.invalid).prop_map(parse),
    ]
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Camera,
    Source,
    Composite,
}

// Mostly combinations that validation accepts, with a small share of each rejected form.
fn function_type(kind: Kind, interpolated: bool) -> BoxedStrategy<Option<&'static str>> {
    let numeric = if interpolated {
        prop_oneof![4 => Just(None), 4 => Just(Some("exponential")), 4 => Just(Some("interval"))].boxed()
    } else {
        prop_oneof![5 => Just(None), 1 => Just(Some("exponential")), 6 => Just(Some("interval"))].boxed()
    };
    match kind {
        Kind::Camera => prop_oneof![
            20 => numeric,
            1 => Just(Some("categorical")),
            1 => Just(Some("identity")),
            1 => Just(Some("linear")),
        ]
        .boxed(),
        Kind::Source => prop_oneof![
            12 => numeric,
            6 => Just(Some("categorical")),
            5 => Just(Some("identity")),
            1 => Just(Some("linear")),
        ]
        .boxed(),
        Kind::Composite => prop_oneof![
            12 => numeric,
            6 => Just(Some("categorical")),
            1 => Just(Some("identity")),
        ]
        .boxed(),
    }
}

fn function(prop: &'static Property) -> impl Strategy<Value = Json> {
    // Property and zoom functions where the property allows them, plus some that it rejects.
    let (data, zoom, interpolated) = capabilities(prop);
    let (camera, feature) = match (zoom, data) {
        (true, true) => (2, 2),
        (true, false) => (20, 1),
        (false, true) => (1, 10),
        (false, false) => (1, 1),
    };
    let kind = prop_oneof![
        camera => Just(Kind::Camera),
        feature => Just(Kind::Source),
        feature => Just(Kind::Composite),
    ];
    let base = prop_oneof![
        16 => Just(None),
        4 => Just(Some(json!(1))),
        8 => Just(Some(json!(2))),
        4 => Just(Some(json!(0.5))),
        4 => Just(Some(json!(1.5))),
        1 => Just(Some(json!(0))),
        1 => Just(Some(json!("2"))),
    ];
    let default = prop_oneof![3 => Just(None), 2 => output(prop).prop_map(Some)];
    let space = if prop.color {
        prop_oneof![
            4 => Just(None),
            2 => Just(Some("rgb")),
            3 => Just(Some("lab")),
            3 => Just(Some("hcl")),
            1 => Just(Some("hsv")),
        ]
        .boxed()
    } else {
        prop_oneof![60 => Just(None), 1 => Just(Some("lab"))].boxed()
    };
    let key = prop_oneof![
        30 => prop::sample::select(FUNCTION_KEYS).prop_map(|k| json!(k)),
        1 => Just(json!(1)),
    ];
    let count = prop_oneof![1 => Just(0usize), 30 => 1..5usize];
    kind.prop_flat_map(move |kind| {
        let row = (
            prop::sample::select(ZOOM_STOPS),
            number_input(),
            any_input(),
            prop_oneof![30 => Just(false), 1 => Just(true)],
            output(prop),
        )
            .boxed();
        (
            Just(kind),
            function_type(kind, interpolated),
            base.clone(),
            default.clone(),
            space.clone(),
            key.clone(),
            count.clone().prop_flat_map(move |n| prop::collection::vec(row.clone(), n)),
            prop_oneof![15 => Just(true), 1 => Just(false)],
            prop_oneof![8 => Just(true), 1 => Just(false)],
        )
    })
    .prop_map(|(kind, ty, base, default, space, key, rows, sorted, omit_stops)| {
        let mut f = serde_json::Map::new();
        if let Some(ty) = ty {
            f.insert("type".into(), json!(ty));
        }
        if kind != Kind::Camera {
            f.insert("property".into(), key);
        }
        if let Some(b) = base {
            f.insert("base".into(), b);
        }
        if let Some(d) = default {
            f.insert("default".into(), d);
        }
        if let Some(s) = space {
            f.insert("colorSpace".into(), json!(s));
        }
        // Categorical keys keep the type of the first stop unless a mixed key is drawn.
        let categorical = ty == Some("categorical");
        let mut rows: Vec<(f64, Json, Json)> = rows
            .into_iter()
            .map(|(zoom, number, any, mixed, out)| {
                let input = if categorical || mixed { any } else { number };
                (zoom, input, out)
            })
            .collect();
        if categorical && let Some(first) = rows.first().map(|r| r.1.clone()) {
            let same = |v: &Json| std::mem::discriminant(v) == std::mem::discriminant(&first);
            let n = rows.len();
            // Retain mixed keys in one of four functions.
            if n % 4 != 3 {
                rows.retain(|r| same(&r.1));
            }
        }
        if sorted {
            let order = |v: &Json| (v.as_f64().unwrap_or(f64::INFINITY), v.to_string());
            let by_input = |a: &(f64, Json, Json), b: &(f64, Json, Json)| {
                let (x, y) = (order(&a.1), order(&b.1));
                x.0.total_cmp(&y.0).then(x.1.cmp(&y.1))
            };
            match kind {
                Kind::Camera => rows.sort_by(|a, b| a.0.total_cmp(&b.0)),
                Kind::Source => rows.sort_by(by_input),
                Kind::Composite => rows.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| by_input(a, b))),
            }
        }
        let stops: Vec<Json> = rows
            .into_iter()
            .map(|(zoom, input, out)| match kind {
                Kind::Camera => json!([zoom, out]),
                Kind::Source => json!([input, out]),
                Kind::Composite => json!([{"zoom": zoom, "value": input}, out]),
            })
            .collect();
        // Identity functions have no stops. Keep some to test rejection.
        if ty != Some("identity") || !omit_stops {
            f.insert("stops".into(), Json::Array(stops));
        }
        Json::Object(f)
    })
}

fn property_value() -> impl Strategy<Value = (&'static Property, Json)> {
    (0..PROPERTIES.len()).prop_flat_map(|i| {
        let prop: &'static Property = &PROPERTIES[i];
        prop_oneof![30 => function(prop), 1 => output(prop)].prop_map(move |value| (prop, value))
    })
}

pub(super) fn requests(count: usize, seed: u64, mode: Generator) -> Box<dyn Iterator<Item = Json>> {
    let mut runner = runner(seed);
    match mode {
        Generator::Filter => {
            let cases: Vec<_> = filter_features().into_iter().map(|feature| json!({"feature": feature})).collect();
            let strategy = filter();
            Box::new((0..count).map(move |_| {
                let expression = strategy.new_tree(&mut runner).expect("unfiltered strategy").current();
                json!({"mode": "filter", "expression": expression, "cases": cases})
            }))
        }
        Generator::Function | Generator::FunctionConvert => {
            let name = if matches!(mode, Generator::Function) { "function" } else { "function-convert" };
            let cases: Vec<_> = ZOOMS
                .iter()
                .flat_map(|zoom| {
                    function_features().into_iter().map(move |feature| json!({"zoom": zoom, "feature": feature}))
                })
                .collect();
            let strategy = property_value();
            Box::new((0..count).map(move |_| {
                let (prop, expression) = strategy.new_tree(&mut runner).expect("unfiltered strategy").current();
                json!({"mode": name, "layerType": prop.layer, "property": prop.path,
                    "expression": expression, "cases": cases})
            }))
        }
        _ => unreachable!("not a legacy generator"),
    }
}
