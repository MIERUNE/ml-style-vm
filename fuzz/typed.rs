//! Local type rules for expression mutations. Calling the instrumented compiler
//! here would feed coverage from the mutator itself back to libFuzzer.
use super::{Json, Rng, json};
use Ty::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Number,
    Boolean,
    Text,
    Color,
}

// The return type also describes every operand.
fn homogeneous(op: &str) -> Option<Ty> {
    match op {
        "+" | "-" | "*" | "/" | "%" | "^" | "min" | "max" | "abs" | "round" | "floor" | "ceil" | "sqrt" | "sin"
        | "cos" | "tan" | "asin" | "acos" | "atan" | "ln" | "log2" | "log10" => Some(Number),
        "all" | "any" | "!" => Some(Boolean),
        "upcase" | "downcase" => Some(Text),
        _ => None,
    }
}

fn output(node: &Json) -> Option<Ty> {
    match node {
        Json::Number(_) => return Some(Number),
        Json::Bool(_) => return Some(Boolean),
        Json::String(_) => return Some(Text),
        _ => {}
    }
    let args = node.as_array()?;
    match args.first()?.as_str()? {
        "length" | "index-of" | "number" | "to-number" | "zoom" | "pi" | "e" | "ln2" | "distance" => Some(Number),
        "has" | "in" | "within" | "==" | "!=" | "<" | ">" | "<=" | ">=" | "boolean" | "to-boolean" => Some(Boolean),
        "string" | "to-string" | "typeof" | "concat" | "geometry-type" | "number-format" | "join" => Some(Text),
        "to-color" | "rgb" | "rgba" | "interpolate-hcl" | "interpolate-lab" | "interpolate-oklab"
        | "interpolate-oklch" => Some(Color),
        "case" | "step" => output(args.get(2)?),
        "match" => output(args.get(3)?),
        "interpolate" => match output(args.get(4)?)? {
            Text => Some(Color), // CSS strings in a color property.
            ty => Some(ty),
        },
        "coalesce" => output(args.get(1)?),
        "let" if args.len() >= 4 => output(args.last()?),
        op => homogeneous(op),
    }
}

// Pick an expression slot, never a match label, stop, interpolation method,
// binding name or literal payload. Preserve the input of a zoom curve.
fn child(args: &[Json], ty: Ty, rng: &mut Rng) -> Option<(usize, Ty)> {
    let n = args.len();
    if n < 2 {
        return None;
    }
    Some(match args[0].as_str()? {
        "concat" => {
            let i = 1 + rng.index(n - 1);
            (i, output(&args[i]).unwrap_or(Text))
        }
        "==" | "!=" | "<" | ">" | "<=" | ">=" if n == 3 => {
            let i = 1 + rng.index(2);
            (i, output(&args[i]).or_else(|| output(&args[3 - i]))?)
        }
        "case" if n >= 4 && n % 2 == 0 => {
            let i = 1 + rng.index(n - 1);
            (i, if i % 2 == 1 && i != n - 1 { Boolean } else { ty })
        }
        "match" if n >= 5 && n % 2 == 1 => ((3 + 2 * rng.index((n - 1) / 2)).min(n - 1), ty),
        "step" if n >= 5 && n % 2 == 1 => (2 + 2 * rng.index((n - 1) / 2), ty),
        "interpolate" | "interpolate-hcl" | "interpolate-lab" | "interpolate-oklab" | "interpolate-oklch"
            if n >= 5 && n % 2 == 1 =>
        {
            (4 + 2 * rng.index((n - 3) / 2), ty)
        }
        "let" if n >= 4 && n % 2 == 0 => (n - 1, ty),
        op => (1 + rng.index(n - 1), homogeneous(op)?),
    })
}

fn number(rng: &mut Rng) -> Json {
    json!(rng.pick([-1., -0., 0., 0.5, 1., 2., 7.999999999999999, 8., 14.5]))
}

fn numeric_input(rng: &mut Rng) -> Json {
    array!("number", array!("get", rng.pick(["x", "y", "absent"])), number(rng))
}

fn leaf(ty: Ty, rng: &mut Rng) -> Json {
    match ty {
        Number if rng.index(3) == 0 => number(rng),
        Number => numeric_input(rng),
        Boolean => match rng.index(5) {
            0 => json!(["has", rng.pick(["x", "name", "class", "absent"])]),
            1 => json!(["==", ["geometry-type"], rng.pick(["Point", "LineString", "Polygon"])]),
            2 => json!(["in", ["get", "class"], ["literal", ["road", "rail"]]]),
            3 => json!([rng.pick(["==", "!="]), ["get", "class"], rng.pick(["road", "rail"])]),
            _ => array!(rng.pick(["<", "<=", ">", ">="]), numeric_input(rng), number(rng)),
        },
        Text => json!(rng.pick(["", "road", "rail", "ab", "東京"])),
        Color => json!(["to-color", rng.pick(["red", "blue", "#00ff0080", "transparent"])]),
    }
}

// Add one layer with a sibling of the same type. Repeated mutations can
// build deeper programs without duplicating the selected subtree.
fn wrap(value: Json, ty: Ty, rng: &mut Rng) -> Json {
    let other = leaf(ty, rng);
    match rng.index(6) {
        0 => array!("case", leaf(Boolean, rng), value, other),
        1 => array!("step", numeric_input(rng), value, number(rng), other),
        2 if matches!(ty, Number | Color) => {
            array!("interpolate", json!(["linear"]), numeric_input(rng), 0, value, 8, other)
        }
        3 => array!("match", json!(["get", "class"]), json!(["road", "rail"]), value, other),
        _ => match ty {
            Number => array!(rng.pick(["+", "-", "*", "min", "max"]), value, other),
            Boolean => array!(rng.pick(["all", "any"]), value, other),
            Text => array!("concat", value, array!("string", json!(["get", "name"]), other)),
            Color => array!("match", json!(["get", "x"]), 2, value, 0, other, leaf(Color, rng)),
        },
    }
}

pub(super) fn edit(mut node: &mut Json, rng: &mut Rng) {
    let Some(mut ty) = output(node) else {
        // A dynamic or unrecognized root can start a new bounded, typed tree.
        let ty = rng.pick([Number, Boolean, Number, Boolean, Text, Color]);
        *node = wrap(leaf(ty, rng), ty, rng);
        return;
    };
    while let Some(args) = node.as_array() {
        // Wrapping a zoom curve inside an arithmetic operator would make it
        // invalid as a property. Edit one of its outputs instead.
        let camera = match args.first().and_then(Json::as_str) {
            Some("step") => node[1][0] == "zoom",
            Some(op) if op.starts_with("interpolate") => node[2][0] == "zoom",
            _ => false,
        };
        if !camera && rng.index(4) == 0 {
            break;
        }
        let Some((i, expected)) = child(args, ty, rng) else { break };
        node = &mut node[i];
        ty = expected;
    }
    // Include shrinking edits so repeated mutations can also simplify a program.
    *node = match rng.index(3) {
        0 => leaf(ty, rng),
        1 if output(node) == Some(ty) => wrap(node.take(), ty, rng),
        _ => wrap(leaf(ty, rng), ty, rng),
    };
}

#[test]
fn selects_expression_slots_only() {
    for (parent, slots) in [
        (
            json!(["case", true, 1, false, 2, 3]),
            vec![(1, Boolean), (2, Number), (3, Boolean), (4, Number), (5, Number)],
        ),
        (json!(["match", ["get", "k"], ["a", "b"], 1, "c", 2, 3]), vec![(3, Number), (5, Number), (6, Number)]),
        (json!(["step", ["zoom"], 1, 5, 2, 8, 3]), vec![(2, Number), (4, Number), (6, Number)]),
        (json!(["interpolate", ["exponential", 1.2], ["zoom"], 0, 1, 8, 3]), vec![(4, Number), (6, Number)]),
        (json!(["let", "x", 3, 1]), vec![(3, Number)]),
        (json!(["literal", ["+", 1, 2]]), vec![]),
    ] {
        let mut seen = Vec::new();
        let mut rng = Rng(42);
        for _ in 0..128 {
            if let Some(slot) = child(parent.as_array().unwrap(), Number, &mut rng) {
                assert!(slots.contains(&slot), "{parent} {slot:?}");
                if !seen.contains(&slot) {
                    seen.push(slot);
                }
            }
        }
        assert_eq!(seen.len(), slots.len(), "{parent}");
    }
}

#[cfg(verify_types)]
#[test]
fn mutations_compile_with_the_original_type() {
    use ml_style_vm::{EvalContext, Feature, GeometryType, compile_expression, compile_property_expression};
    let feature = Feature::default().with_geometry_type(GeometryType::Point);
    let ctx = EvalContext::at_zoom(8.).with_feature(&feature);
    let spec = json!({"type":"number", "property-type":"data-driven",
        "expression":{"interpolated":true,"parameters":["zoom","feature"]}});
    for (name, input) in [
        ("number", json!(["interpolate", ["linear"], ["zoom"], 0, 0, 8, ["number", ["get", "x"], 1]])),
        ("boolean", json!(["all", ["has", "x"], [">=", ["number", ["get", "x"], 1], 0]])),
        ("string", json!(["match", ["get", "class"], ["road", "rail"], "a", "b"])),
        ("color", json!(["case", ["has", "x"], ["rgb", 255, 0, 0], ["to-color", "blue"]])),
    ] {
        for seed in 1..=128 {
            let mut node = input.clone();
            let mut rng = Rng(seed);
            for _ in 0..3 {
                edit(&mut node, &mut rng);
                let e = compile_expression(&node, &json!({}), None).unwrap_or_else(|err| panic!("{node}: {err:?}"));
                assert_eq!(e.type_name(), name, "{node}");
                assert!(e.try_evaluate(&ctx).is_ok(), "{node}");
                if name == "number" {
                    assert_eq!(node[0], "interpolate");
                    assert_eq!(node[2], json!(["zoom"]));
                    compile_property_expression(&node, &spec, None).unwrap_or_else(|err| panic!("{node}: {err:?}"));
                }
            }
        }
    }
}

#[cfg(verify_types)]
#[test]
fn preserves_known_types_in_style_seeds() {
    use ml_style_vm::compile_expression;
    let seeds: Vec<Json> = serde_json::from_str(include_str!("style-seeds.json")).unwrap();
    let mut checked = 0;
    for input in seeds {
        // The corpus includes legacy filters, literal arrays and invalid expressions.
        let Some(ty) = output(&input) else { continue };
        let Ok(original) = compile_expression(&input, &json!({}), None) else { continue };
        let name = match ty {
            Number => "number",
            Boolean => "boolean",
            Text => "string",
            Color => "color",
        };
        assert_eq!(original.type_name(), name, "{input}");
        for seed in 1..=32 {
            let mut node = input.clone();
            edit(&mut node, &mut Rng(seed));
            let e =
                compile_expression(&node, &json!({}), None).unwrap_or_else(|err| panic!("{input} -> {node}: {err:?}"));
            assert_eq!(e.type_name(), name, "{input} -> {node}");
        }
        checked += 1;
    }
    assert!(checked > 0);
}
