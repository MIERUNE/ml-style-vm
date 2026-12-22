//! Inspect static execution paths in a style without evaluating any features.
//! With internal-filter-profile, pass --zoom Z before the files to inspect prepared scans.
use ml_style_vm::{
    Expression, PropertyValue,
    internal_testing::{Backend, backend},
    style::{CompiledLayers, Declared},
};
use serde_json::{Value, json};
#[cfg(feature = "internal-filter-profile")]
use std::collections::BTreeMap;

#[derive(Default)]
struct Paths {
    constant: usize,
    vm: usize,
    instructions: usize,
    ir: usize,
    label: usize,
    tree: Vec<String>,
    #[cfg(feature = "internal-filter-profile")]
    prepared: Option<Prepared>,
}

#[cfg(feature = "internal-filter-profile")]
#[derive(Default)]
struct Prepared {
    zoom: f64,
    original_fallbacks: BTreeMap<String, usize>,
    backends: BTreeMap<&'static str, usize>,
    fallbacks: BTreeMap<String, usize>,
}

#[cfg(feature = "internal-filter-profile")]
impl Prepared {
    fn expression(&mut self, expression: &Expression) {
        let path = ml_style_vm::filter_profile::inspect(expression, self.zoom);
        let backend = match path.at_zoom {
            Backend::Literal => "constant",
            Backend::Vm { .. } => "vm",
            Backend::Ir => "ir",
            Backend::Label => "label",
            Backend::Ast => "tree",
        };
        *self.backends.entry(backend).or_default() += 1;
        for (reason, counts) in
            [(path.original_fallback, &mut self.original_fallbacks), (path.zoom_fallback, &mut self.fallbacks)]
        {
            if let Some(reason) = reason {
                *counts.entry(format!("{reason:?}")).or_default() += 1;
            }
        }
    }
}

impl Paths {
    fn expression(&mut self, expression: &Expression, name: impl FnOnce() -> String) {
        #[cfg(feature = "internal-filter-profile")]
        if let Some(prepared) = &mut self.prepared {
            prepared.expression(expression);
        }
        match backend(expression) {
            Backend::Literal => self.constant += 1,
            Backend::Vm { instructions } => {
                self.vm += 1;
                self.instructions += instructions;
            }
            Backend::Ir => self.ir += 1,
            Backend::Label => self.label += 1,
            Backend::Ast => self.tree.push(name()),
        }
    }

    fn property(&mut self, value: &PropertyValue, layer: &str, key: &str) {
        if let Some(expr) = value.as_expression() {
            self.expression(expr, || format!("{layer}/{key}"));
        } else if value.as_literal().is_some() {
            self.constant += 1;
            #[cfg(feature = "internal-filter-profile")]
            if let Some(prepared) = &mut self.prepared {
                *prepared.backends.entry("constant").or_default() += 1;
            }
        }
    }

    fn report(&self) -> Value {
        let report = json!({"constant":self.constant, "vm":self.vm, "instructions":self.instructions,
            "ir":self.ir, "label":self.label, "tree":self.tree.len(), "tree_sites":self.tree});
        #[cfg(feature = "internal-filter-profile")]
        if let Some(p) = &self.prepared {
            let mut report = report;
            report["tree_reasons"] = json!(p.original_fallbacks);
            report["prepared"] = json!({"zoom": p.zoom, "backends": p.backends, "tree_reasons": p.fallbacks});
            return report;
        }
        report
    }
}

fn profile(style: &Value, _zoom: Option<f64>) -> Value {
    let (layers, diagnostics) = CompiledLayers::compile(style);
    let (mut filters, mut paint, mut layout) = (Paths::default(), Paths::default(), Paths::default());
    #[cfg(feature = "internal-filter-profile")]
    if let Some(zoom) = _zoom {
        for paths in [&mut filters, &mut paint, &mut layout] {
            paths.prepared = Some(Prepared { zoom, ..Default::default() });
        }
    }
    for layer in &layers {
        if let Some(expr) = layer.filter() {
            filters.expression(expr, || layer.id().to_owned());
        }
        for (key, form) in layer.paint_properties().declarations() {
            if form == Declared::Expression {
                paint.property(layer.paint(key), layer.id(), key);
            }
        }
        for (key, form) in layer.layout_properties().declarations() {
            if form == Declared::Expression {
                layout.property(layer.layout(key), layer.id(), key);
            }
        }
    }
    json!({"layers":layers.len(),"diagnostics":diagnostics.len(),
        "filters":filters.report(),"paint":paint.report(),"layout":layout.report()})
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut files = std::env::args().skip(1).peekable();
    #[cfg(feature = "internal-filter-profile")]
    let zoom = if files.next_if(|s| s == "--zoom").is_some() {
        let z: f64 = files.next().ok_or("expected --zoom Z")?.parse()?;
        if !z.is_finite() {
            return Err("expected a finite zoom".into());
        }
        Some(z)
    } else {
        None
    };
    #[cfg(not(feature = "internal-filter-profile"))]
    let zoom = None;
    if files.peek().is_none() {
        return Err("pass at least one style JSON path".into());
    }
    for file in files {
        let style = serde_json::from_slice(&std::fs::read(&file)?)?;
        let mut result = profile(&style, zoom);
        result["file"] = Value::String(file);
        println!("{result}");
    }
    Ok(())
}

#[test]
fn counts_expression_sites_without_literal_properties_or_defaults() {
    let result = profile(
        &json!({"version":8,"layers":[{"id":"roads","type":"line","source":"roads",
        "filter":["==",["get","class"],"primary"],"paint":{"line-color":"red","line-width":["+",1,2]}}]}),
        None,
    );
    assert_eq!(result["diagnostics"], 0);
    assert_eq!(result["paint"]["constant"], 1);
    assert_eq!(result["filters"]["vm"], 1);
    assert_eq!(result["layout"]["constant"], 0);
}

#[test]
#[cfg(feature = "internal-filter-profile")]
fn reports_prepared_paths_and_camera_exclusions_separately() {
    let style = json!({"version":8, "layers":[{"id":"names","type":"symbol","source":"places",
    "layout":{
        "text-field":["get","name"],
        "text-size":["step",["zoom"],["number",["get","size"]],10,["length",["concat",["get","name"],"!"]]],
        "text-padding":["step",["zoom"],2,10,3]
    }}]});
    let result = profile(&style, Some(9.));
    assert_eq!(result["layout"]["tree_reasons"]["CameraOnly"], 1);
    assert_eq!(result["layout"]["prepared"]["backends"]["label"], 1);
    assert_eq!(result["layout"]["prepared"]["backends"]["tree"], 1);
    assert_eq!(profile(&style, Some(10.))["layout"]["prepared"]["backends"]["tree"], 2);
}
