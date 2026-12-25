use ml_style_vm::{
    EvalContext, Expression, Feature, GeometryType, GlobalState, Object, PropertyValue, Value,
    analysis::Dependencies as D,
    analysis::ExecutionPath,
    analysis::PropertyKeys,
    style::{self, Severity, Style, StyleLimits},
};
use serde_json::{Value as J, json};
use std::{
    env, fs,
    io::{self, Read, Write},
    process::ExitCode,
};

const USAGE: &str = "ml-style validate|lint|inspect FILE
ml-style explain FILE [--layer ID] [--summary]
ml-style eval FILE --zoom Z [--filter-zoom Z] [--layer ID] [--feature JSON|@FILE] [--feature-state JSON|@FILE] [--global-state JSON|@FILE]
ml-style requirements FILE [--zoom Z] [--filter-zoom Z]
ml-style migrate FILE [-o NEW_FILE]
ml-style optimize FILE [--reorder-labels] [--simplify-cases] [--prune-by-filter] [-o NEW_FILE]
All commands accept [--max-bytes N] [--max-values N] [--max-layers N] after FILE.
Use - for stdin. Output is JSON.";

fn read_style(input: impl Read, limits: StyleLimits) -> Result<J, String> {
    if limits == StyleLimits::default() {
        return serde_json::from_reader(io::BufReader::new(input)).map_err(|e| e.to_string());
    }
    let mut bytes = Vec::new();
    let max = limits.max_bytes.unwrap_or(usize::MAX);
    // The extra byte distinguishes an exact fit from a truncated JSON prefix.
    input.take((max as u64).saturating_add(1)).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() > max {
        return Err(format!("Style JSON exceeds the limit of {max} bytes."));
    }
    let text = std::str::from_utf8(&bytes).map_err(|e| e.to_string())?;
    limits.parse_json(text).map_err(|errors| errors[0].message.clone())
}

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

#[derive(Default)]
struct PathCounts {
    constant: usize,
    compiled: usize,
    interpreted: usize,
}

impl PathCounts {
    fn record(&mut self, execution: ExecutionPath, site: impl FnOnce() -> String, interpreted: &mut Vec<String>) {
        match execution {
            ExecutionPath::Constant => self.constant += 1,
            ExecutionPath::Compiled => self.compiled += 1,
            _ => {
                self.interpreted += 1;
                interpreted.push(site());
            }
        }
    }

    fn record_property(&mut self, p: &PropertyValue, site: impl FnOnce() -> String, interpreted: &mut Vec<String>) {
        if let Some(expr) = p.as_expression() {
            self.record(expr.explain().execution, site, interpreted);
        } else if p.as_literal().is_some() {
            self.constant += 1;
        } else {
            self.interpreted += 1;
            interpreted.push(site());
        }
    }

    fn to_json(&self) -> J {
        json!({"constant": self.constant, "compiled": self.compiled, "interpreted": self.interpreted})
    }
}

fn summarize(doc: Style, id: Option<String>) -> Result<J, String> {
    let mut layers = 0usize;
    let mut incomplete_layers = 0usize;
    let mut filters = PathCounts::default();
    let mut paint = PathCounts::default();
    let mut layout = PathCounts::default();
    let mut interpreted_sites = Vec::new();
    for l in doc.layers() {
        if id.as_ref().is_some_and(|id| *id != l.id()) {
            continue;
        }
        layers += 1;
        if l.has_uncompiled_inputs() {
            incomplete_layers += 1;
        }
        if let Some(f) = l.filter() {
            filters.record(f.explain().execution, || format!("{}/filter", l.id()), &mut interpreted_sites);
        }
        for (k, _) in l.paint_properties().declarations() {
            paint.record_property(l.paint(k), || format!("{}/paint/{k}", l.id()), &mut interpreted_sites);
        }
        for (k, _) in l.layout_properties().declarations() {
            layout.record_property(l.layout(k), || format!("{}/layout/{k}", l.id()), &mut interpreted_sites);
        }
    }
    if layers == 0
        && let Some(id) = id
    {
        return Err(format!("No layer named {id:?}."));
    }
    Ok(json!({
        "layers": layers,
        "incomplete_layers": incomplete_layers,
        "filters": filters.to_json(),
        "paint": paint.to_json(),
        "layout": layout.to_json(),
        "interpreted_sites": interpreted_sites,
    }))
}

fn parse_json_arg(arg: &str, flag: &str) -> Result<J, String> {
    if let Some(path) = arg.strip_prefix('@') {
        serde_json::from_reader(io::BufReader::new(fs::File::open(path).map_err(|e| format!("{path}: {e}"))?))
            .map_err(|e| format!("{path}: {e}"))
    } else {
        serde_json::from_str(arg).map_err(|e| format!("{flag}: {e}"))
    }
}

fn json_to_object(value: &J, flag: &str) -> Result<Object, String> {
    let Some(map) = value.as_object() else {
        return Err(format!("{flag} expects a JSON object."));
    };
    let mut obj = Object::with_capacity(map.len());
    for (k, v) in map {
        obj.insert(k.as_str().into(), Value::from_json(v));
    }
    Ok(obj)
}

fn parse_feature(value: &J) -> Result<Feature, String> {
    let Some(map) = value.as_object() else {
        return Err("--feature expects a GeoJSON Feature or property object.".into());
    };
    if map.get("type").and_then(J::as_str) == Some("Feature") {
        let props = match map.get("properties") {
            None | Some(J::Null) => Object::new(),
            Some(v) => json_to_object(v, "--feature properties")?,
        };
        let mut feature = Feature::from_properties(props);
        if let Some(id) = map.get("id")
            && !id.is_null()
        {
            feature = feature.with_id(Value::from_json(id));
        }
        if let Some(geom) = map.get("geometry")
            && !geom.is_null()
        {
            let kind = geom
                .as_object()
                .and_then(|g| g.get("type"))
                .and_then(J::as_str)
                .ok_or("--feature geometry must be an object with a string \"type\".")?;
            let gt = match kind {
                "Point" | "MultiPoint" => GeometryType::Point,
                "LineString" | "MultiLineString" => GeometryType::LineString,
                "Polygon" | "MultiPolygon" => GeometryType::Polygon,
                _ => return Err(format!("Unsupported GeoJSON geometry type {kind:?}.")),
            };
            feature = feature.with_geometry_type(gt);
        }
        Ok(feature)
    } else {
        Ok(Feature::from_properties(json_to_object(value, "--feature")?))
    }
}

struct EvalArgs {
    zoom: Option<f64>,
    filter_zoom: Option<f64>,
    layer: Option<String>,
    feature: Option<Feature>,
    feature_state: Option<Object>,
    global_state: Option<GlobalState>,
}

fn evaluate_style(doc: Style, args: EvalArgs) -> Result<J, String> {
    let zoom = args.zoom.ok_or("eval requires --zoom Z.")?;
    let filter_zoom = args.filter_zoom.unwrap_or(zoom);
    let mut display_ctx = EvalContext::at_zoom(zoom);
    let mut filter_ctx = EvalContext::at_zoom(filter_zoom);
    if let Some(ref gs) = args.global_state {
        display_ctx = display_ctx.with_global_state(gs.clone());
        filter_ctx = filter_ctx.with_global_state(gs.clone());
    }
    match (&args.feature, &args.feature_state) {
        (Some(f), Some(state)) => {
            display_ctx = display_ctx.with_feature_and_state(f, state);
            filter_ctx = filter_ctx.with_feature(f);
        }
        (Some(f), None) => {
            display_ctx = display_ctx.with_feature(f);
            filter_ctx = filter_ctx.with_feature(f);
        }
        (None, Some(_)) => return Err("--feature-state requires --feature.".into()),
        (None, None) => {}
    }
    let mut found_layer = false;
    let mut result = Vec::new();
    for l in doc.layers() {
        if args.layer.as_ref().is_some_and(|id| *id != l.id()) {
            continue;
        }
        found_layer = true;
        let visible = !l.is_hidden(&display_ctx);
        let matched = l.filter().is_none_or(|f| f.evaluate(&filter_ctx).is_truthy());
        if args.layer.is_none() && (!visible || (args.feature.is_some() && !matched)) {
            continue;
        }
        let paint: J = l
            .paint_properties()
            .declarations()
            .map(|(k, _)| (k, l.paint(k).evaluate(&display_ctx).to_json()))
            .collect();
        let layout: J = l
            .layout_properties()
            .declarations()
            .map(|(k, _)| (k, l.layout(k).evaluate(&display_ctx).to_json()))
            .collect();
        result.push(json!({
            "id": l.id(),
            "type": l.layer_type().name(),
            "visible": visible,
            "matched": matched,
            "needs_geometry": l.needs_geometry(),
            "paint": paint,
            "layout": layout,
        }));
    }
    if !found_layer && let Some(id) = args.layer {
        return Err(format!("No layer named {id:?}."));
    }
    Ok(J::Array(result))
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
    let mut limits = StyleLimits::default();
    let mut layer = None;
    let mut explain_summary = false;
    let mut eval_zoom = None;
    let mut eval_filter_zoom = None;
    let mut eval_feature = None;
    let mut eval_feature_state = None;
    let mut eval_global_state = None;
    let mut filter_zooms = None;
    let mut zooms = f64::NEG_INFINITY..f64::INFINITY;
    let mut options = style::OptimizationOptions::default();
    let mut output = None;
    while let Some(arg) = args.next() {
        match (cmd.as_str(), arg.as_str()) {
            (_, "--max-bytes" | "--max-values" | "--max-layers") => {
                let limit = args
                    .next()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| format!("Expected a non-negative integer for {arg}."))?;
                let field = match arg.as_str() {
                    "--max-bytes" => &mut limits.max_bytes,
                    "--max-values" => &mut limits.max_values,
                    _ => &mut limits.max_layers,
                };
                if field.replace(limit).is_some() {
                    return Err(format!("Repeated option {arg}."));
                }
            }
            ("explain" | "eval", "--layer") => layer = Some(args.next().ok_or(USAGE)?),
            ("explain", "--summary") => explain_summary = true,
            ("eval", "--zoom" | "--filter-zoom") => {
                let z: f64 = args
                    .next()
                    .and_then(|s| s.parse().ok())
                    .filter(|z: &f64| z.is_finite())
                    .ok_or("Expected a finite zoom.")?;
                if arg == "--filter-zoom" {
                    eval_filter_zoom = Some(z);
                } else {
                    eval_zoom = Some(z);
                }
            }
            ("eval", "--feature") => {
                let raw = args.next().ok_or(USAGE)?;
                eval_feature = Some(parse_feature(&parse_json_arg(&raw, "--feature")?)?);
            }
            ("eval", "--feature-state") => {
                let raw = args.next().ok_or(USAGE)?;
                eval_feature_state =
                    Some(json_to_object(&parse_json_arg(&raw, "--feature-state")?, "--feature-state")?);
            }
            ("eval", "--global-state") => {
                let raw = args.next().ok_or(USAGE)?;
                let value = parse_json_arg(&raw, "--global-state")?;
                let gs = GlobalState::from_values(&value).map_err(|errs| format!("--global-state: {errs:?}"))?;
                eval_global_state = Some(gs);
            }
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
    let mut style = if file == "-" {
        read_style(io::stdin().lock(), limits)?
    } else {
        read_style(fs::File::open(&file).map_err(|e| format!("{file}: {e}"))?, limits)?
    };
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
        "explain" => {
            let doc = Style::parse_lenient(style);
            if explain_summary { summarize(doc, layer)? } else { describe(doc, layer)? }
        }
        "eval" => evaluate_style(
            Style::parse_lenient(style),
            EvalArgs {
                zoom: eval_zoom,
                filter_zoom: eval_filter_zoom,
                layer,
                feature: eval_feature,
                feature_state: eval_feature_state,
                global_state: eval_global_state,
            },
        )?,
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
