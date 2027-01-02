//! Count feature-dependent line and fill paint in whole styles.
//! See README.md for the commands. Copy to examples/ before building.
use ml_style_vm::{
    EvalContext,
    analysis::Dependencies,
    style::{Layer, LayerType, Style},
};
use serde_json::Value as J;

const LINE: &[&str] = &["line-color", "line-opacity", "line-width", "line-gap-width", "line-offset", "line-blur"];
const FILL: &[&str] = &["fill-color", "fill-opacity", "fill-outline-color"];

const COLUMNS: [&str; 13] = [
    "layers",
    "dependent",
    "dependent_2plus",
    "properties",
    "solid_lines",
    "solid_constant",
    "solid_simple",
    "line_color",
    "line_color_no_zoom",
    "line_color_no_zoom_classified",
    "color_classified",
    "width_zoom",
    "width_zoom_integer",
];

fn has_zoom(e: &J) -> bool {
    e.as_array().is_some_and(|a| a.first().and_then(J::as_str) == Some("zoom") || a.iter().any(has_zoom))
}

/// An outermost zoom `interpolate` with integer stops and no zoom in its outputs.
fn integer_zoom_interpolate(e: &J) -> bool {
    let Some(a) = e.as_array() else { return false };
    a.first().and_then(J::as_str) == Some("interpolate")
        && a.get(2).is_some_and(has_zoom)
        && a[3..].chunks(2).all(|s| s[0].as_f64().is_some_and(|z| z.fract() == 0.0) && !has_zoom(&s[1]))
}

/// The property is zero for every feature and zoom.
fn always_zero(layer: &Layer, name: &str) -> bool {
    layer.paint(name).input_independent_value().is_some_and(|v| v.as_f64() == Some(0.0))
}

fn survey(json: &str) -> (bool, [usize; 13]) {
    let (strict, style) = match Style::parse_str(json) {
        Ok(style) => (true, style),
        Err(_) => (false, Style::parse_lenient_str(json).unwrap()),
    };
    let raw: J = serde_json::from_str(json).unwrap();
    let mut n = [0; 13];
    for layer in style.layers() {
        let names = match layer.layer_type() {
            LayerType::Line => LINE,
            LayerType::Fill => FILL,
            _ => continue,
        };
        // Resolves global-state toggles with their declared defaults, ignoring minzoom.
        if layer.layout("visibility").evaluate(&EvalContext::default()).as_str() == Some("none") {
            continue;
        }
        let source = raw["layers"].as_array().unwrap().iter().find(|l| l["id"] == layer.id()).unwrap();
        let mut dependent = 0;
        for &name in names {
            let property = layer.paint(name);
            if property.is_feature_constant() {
                continue;
            }
            dependent += 1;
            let zoom = property.dependencies().contains(Dependencies::ZOOM);
            let classified = property.color_classification().is_some();
            n[10] += usize::from(classified);
            if name == "line-color" {
                n[7] += 1;
                n[8] += usize::from(!zoom);
                n[9] += usize::from(!zoom && classified);
            }
            if name == "line-width" && zoom {
                n[11] += 1;
                n[12] += usize::from(integer_zoom_interpolate(&source["paint"][name]));
            }
        }
        n[0] += 1;
        n[1] += usize::from(dependent > 0);
        n[2] += usize::from(dependent > 1);
        n[3] += dependent;
        let declared = |name: &str| layer.paint_properties().declared(name).is_some();
        if names == LINE && !["line-dasharray", "line-pattern", "line-gradient"].into_iter().any(declared) {
            n[4] += 1;
            n[5] += usize::from(dependent == 0);
            let zero = ["line-gap-width", "line-offset", "line-blur"].into_iter().all(|name| always_zero(layer, name));
            n[6] += usize::from(dependent == 0 && zero);
        }
    }
    (strict, n)
}

fn main() {
    println!("style,strict,{}", COLUMNS.join(","));
    let mut total = [0; 13];
    for path in std::env::args().skip(1) {
        let (strict, n) = survey(&std::fs::read_to_string(&path).unwrap());
        let name = std::path::Path::new(&path).file_stem().unwrap().to_string_lossy().into_owned();
        println!("{name},{strict},{}", n.map(|v| v.to_string()).join(","));
        total.iter_mut().zip(n).for_each(|(t, v)| *t += v);
    }
    println!("total,,{}", total.map(|v| v.to_string()).join(","));
}
