//! Print global-state and feature-state keys per layer entry as JSON lines: [file, layer, entry, keys].
use ml_style_vm::{analysis::PropertyKeys, style::Style};
use serde_json::{Value as J, json};
fn main() {
    for path in std::env::args().skip(1) {
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(input): Result<J, _> = serde_json::from_str(&text) else { continue };
        if !input["layers"].is_array() { continue; }
        let style = Style::parse_lenient(input.clone());
        for (layer, raw) in style.layers().iter().zip(input["layers"].as_array().unwrap()) {
            let mut out = |entry: String, keys: J| println!("{}", json!([path, layer.id(), entry, keys]));
            if let Some(f) = layer.filter() {
                let k = f.global_state_keys();
                if !k.is_empty() { out("filter".into(), json!(k)); }
            }
            for section in ["layout", "paint"] {
                for (name, _) in raw[section].as_object().into_iter().flatten() {
                    let v = if section == "paint" { layer.paint_properties().get(name.as_str()) } else { layer.layout_properties().get(name.as_str()) };
                    let Some(v) = v else { out(format!("{section}.{name}"), json!("missing")); continue };
                    let k = v.global_state_keys();
                    if !k.is_empty() { out(format!("{section}.{name}"), json!(k)); }
                    match v.feature_state_keys() {
                        PropertyKeys::Known(k) if k.is_empty() => {}
                        PropertyKeys::Known(k) => out(format!("fs.{section}.{name}"), json!(k)),
                        PropertyKeys::All => out(format!("fs.{section}.{name}"), json!("*")),
                    }
                }
            }
        }
    }
}
