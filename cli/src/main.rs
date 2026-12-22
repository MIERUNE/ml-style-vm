use ml_style_vm::{
    Expression, PropertyValue, Value,
    analysis::Dependencies as D,
    analysis::ExecutionPath,
    analysis::PropertyKeys,
    style::{self, Severity, Style},
};
use serde_json::{Value as J, json};
use std::{
    env, fs,
    io::{self, Write},
    process::ExitCode,
};

const USAGE: &str = "ml-style validate|lint|inspect FILE
ml-style explain FILE [--layer ID]
ml-style requirements FILE [--zoom Z] [--filter-zoom Z]
ml-style migrate FILE [-o NEW_FILE]
ml-style optimize FILE [--reorder-labels] [--simplify-cases] [--prune-by-filter] [-o NEW_FILE]
Use - for stdin. Output is JSON.";

fn keys(properties: PropertyKeys) -> J {
    match properties {
        PropertyKeys::All => json!("*"),
        PropertyKeys::Known(names) => json!(names),
    }
}

fn explain(expression: &Expression) -> J {
    let plan = expression.explain();
    let inputs = [
        (D::FEATURE_PROPERTIES, "properties"),
        (D::FEATURE_ID, "id"),
        (D::FEATURE_STATE, "feature-state"),
        (D::GEOMETRY_TYPE, "geometry-type"),
        (D::GEOMETRY, "geometry"),
        (D::ZOOM, "zoom"),
        (D::GLOBAL_STATE, "global-state"),
        (D::LINE_PROGRESS, "line-progress"),
        (D::HEATMAP_DENSITY, "heatmap-density"),
        (D::ELEVATION, "elevation"),
        (D::ACCUMULATED, "accumulated"),
        (D::AVAILABLE_IMAGES, "images"),
        (D::SUPPORTED_SCRIPT, "supported-script"),
        (D::PITCH, "pitch"),
        (D::BEARING, "bearing"),
    ]
    .into_iter()
    .filter_map(|(flag, name)| plan.dependencies.contains(flag).then_some(name))
    .collect::<Vec<_>>();
    let execution = match plan.execution {
        ExecutionPath::Constant => "constant",
        ExecutionPath::Compiled => "compiled",
        _ => "interpreted",
    };
    json!({
        "type": plan.result_type, "execution": execution, "properties": keys(plan.properties),
        "inputs": inputs, "zoom_stops": plan.zoom_stops
    })
}

fn property(p: &PropertyValue) -> J {
    if let Some(expr) = p.as_expression() {
        explain(expr)
    } else if let Some(value) = p.as_literal() {
        json!({"execution":"constant","constant":value.to_json()})
    } else {
        json!({"execution":"interpreted","legacy":true,"properties":keys(p.property_keys())})
    }
}

fn describe(doc: Style, id: Option<String>) -> Result<J, String> {
    let mut result = Vec::new();
    for l in doc.layers() {
        if id.as_ref().is_some_and(|id| *id != l.id()) {
            continue;
        }
        let paint: J = l.paint_properties().declarations().map(|(k, _)| (k, property(l.paint(k)))).collect();
        let layout: J = l.layout_properties().declarations().map(|(k, _)| (k, property(l.layout(k)))).collect();
        result.push(json!({
            "id": l.id(), "type": l.layer_type().name(), "filter": l.filter().map(|f| explain(f)),
            "paint": paint, "layout": layout, "incomplete": l.has_uncompiled_inputs()
        }));
    }
    if result.is_empty()
        && let Some(id) = id
    {
        return Err(format!("No layer named {id:?}."));
    }
    Ok(J::Array(result))
}

fn run() -> Result<bool, String> {
    let mut args = env::args().skip(1);
    let cmd = args.next().ok_or(USAGE)?;
    if matches!(cmd.as_str(), "--help" | "-h") {
        println!("{USAGE}");
        return Ok(true);
    }
    let file = args.next().ok_or(USAGE)?;
    let mut layer = None;
    let mut filter_zooms = None;
    let mut zooms = f64::NEG_INFINITY..f64::INFINITY;
    let mut options = style::OptimizationOptions::default();
    let mut output = None;
    while let Some(arg) = args.next() {
        match (cmd.as_str(), arg.as_str()) {
            ("explain", "--layer") => layer = Some(args.next().ok_or(USAGE)?),
            ("requirements", "--zoom" | "--filter-zoom") => {
                let z: f64 = args
                    .next()
                    .and_then(|s| s.parse().ok())
                    .filter(|z: &f64| z.is_finite())
                    .ok_or("Expected a finite zoom.")?;
                if arg == "--filter-zoom" {
                    filter_zooms = Some(z..z.next_up());
                } else {
                    zooms = z..z.next_up();
                }
            }
            ("optimize", "--reorder-labels") => options.reorder_labels = true,
            ("optimize", "--simplify-cases") => options.simplify_cases = true,
            ("optimize", "--prune-by-filter") => options.prune_by_filter = true,
            ("optimize" | "migrate", "-o") => output = Some(args.next().ok_or(USAGE)?),
            _ => return Err(USAGE.into()),
        }
    }
    let mut style: J = if file == "-" {
        serde_json::from_reader(io::stdin().lock())
    } else {
        serde_json::from_reader(io::BufReader::new(fs::File::open(&file).map_err(|e| format!("{file}: {e}"))?))
    }
    .map_err(|e| e.to_string())?;
    let mut ok = true;
    let result = match cmd.as_str() {
        "validate" | "lint" => {
            let issues = if cmd == "lint" { style::lint(&style) } else { style::validate(&style) };
            ok = !issues.iter().any(|d| d.severity == Severity::Error);
            issues
                .iter()
                .map(|d| {
                    json!({
                        "severity":format!("{:?}",d.severity),
                        "code":format!("{:?}",d.code),
                        "path":d.path, "message":d.message
                    })
                })
                .collect::<J>()
        }
        "migrate" => {
            let report = style::migrate(&mut style);
            eprintln!(
                "{} functions, {} filters, {} token strings converted, {} skipped",
                report.converted_functions,
                report.converted_filters,
                report.converted_tokens,
                report.skipped.len()
            );
            for d in report.skipped {
                eprintln!("{}: {}", d.path, d.message);
            }
            style
        }
        "optimize" => {
            let report = style::optimize_with_options(&mut style, &options);
            eprintln!("{} constants folded, {} matches compacted", report.constants_folded, report.matches_compacted);
            if options.prune_by_filter {
                eprintln!("{} matches pruned by filter", report.matches_pruned);
            }
            style
        }
        "inspect" => {
            let doc = Style::parse_lenient(style);
            let sources: Vec<_> = doc.sources().iter().map(|(id, _)| id).collect();
            let layers: Vec<_> = doc
                .layers()
                .iter()
                .map(|l| {
                    json!({
                        "id":l.id(), "type":l.layer_type().name(), "source":l.source(), "source-layer":l.source_layer(),
                        "properties":keys(l.property_keys()),"incomplete":l.has_uncompiled_inputs()
                    })
                })
                .collect();
            json!({"sources":sources,"layers":layers})
        }
        "explain" => describe(Style::parse_lenient(style), layer)?,
        "requirements" => {
            let style_count = style["layers"].as_array().ok_or("Expected a layers array.")?.len();
            let doc = Style::parse_lenient(style);
            if doc.layers().len() != style_count {
                return Err("Missing layer types. Run validate before extracting requirements.".into());
            }
            match filter_zooms {
                Some(filters) => doc.requirements_with_filter_zooms(zooms, filters),
                None => doc.requirements(zooms),
            }
            .into_iter()
            .map(|((source, name), group)| {
                let constraints: J = group
                    .constraints
                    .finite_properties()
                    .map(|(key, v)| (key, J::Array(v.iter().map(Value::to_json).collect())))
                    .collect();
                let ranges: Vec<_> = group.constraints.zoom_ranges().iter().map(|r| [r.start, r.end]).collect();
                json!({
                    "source":source,"source-layer":name,"layers":group.layers,
                    "properties":keys(group.properties),"constraints":constraints,
                    "zoom_ranges":ranges,"needs_geometry":group.needs_geometry
                })
            })
            .collect::<J>()
        }
        _ => return Err(USAGE.into()),
    };
    let mut bytes = serde_json::to_vec_pretty(&result).map_err(|e| e.to_string())?;
    bytes.push(b'\n');
    if let Some(path) = output {
        fs::File::create_new(&path).and_then(|mut f| f.write_all(&bytes)).map_err(|e| format!("{path}: {e}"))?;
    } else {
        io::stdout().lock().write_all(&bytes).map_err(|e| e.to_string())?;
    }
    Ok(ok)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::from(2)
        }
    }
}
