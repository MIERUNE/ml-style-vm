use serde_json::{Value, json};
use std::{
    io::Write,
    process::{Command, Stdio},
};

fn run(args: &[&str], input: &Value, code: i32) -> Value {
    let mut process = Command::new(env!("CARGO_BIN_EXE_ml-style"))
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // Invalid arguments can make the CLI exit before reading the style from stdin.
    if let Err(err) = process.stdin.take().unwrap().write_all(input.to_string().as_bytes()) {
        assert!(code == 2 && err.kind() == std::io::ErrorKind::BrokenPipe, "{err}");
    }
    let output = process.wait_with_output().unwrap();
    assert_eq!(output.status.code(), Some(code), "{}", String::from_utf8_lossy(&output.stderr));
    if code == 2 {
        return Value::Null;
    }
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn input_limits_apply_to_files_and_stdin() {
    let input = json!({"version":8, "sources":{}, "layers":[]});
    let len = input.to_string().len().to_string();
    let flags = ["validate", "-", "--max-bytes", &len, "--max-values", "4", "--max-layers", "0"];
    assert_eq!(run(&flags, &input, 0), json!([]));
    run(&["validate", "-", "--max-values", "3"], &input, 2);
    run(&["lint", "-", "--max-layers", "-1"], &input, 2);
    run(&["lint", "-", "--max-layers", "1", "--max-layers", "2"], &input, 2);

    let file = concat!(env!("CARGO_MANIFEST_DIR"), "/../docs/examples/roads.json");
    run(&["requirements", file, "--max-layers", "0"], &input, 2);
    run(&["validate", file, "--max-bytes", "1"], &input, 2);
}

#[test]
fn byte_limit_rejects_a_complete_prefix_and_an_incomplete_utf8_character() {
    for (input, limit) in [("{}", "1"), ("{} ", "2"), ("海", "1")] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ml-style"))
            .args(["validate", "-", "--max-bytes", limit])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(2));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("bytes"));
    }
}

#[test]
fn explain_reports_static_plans_without_backend_details() {
    let input = json!({"version":8,"sources":{"s":{"type":"geojson","data":"x"}},"layers":[
        {"id":"a","type":"line","source":"s","filter":["==",["+",1,1],2],
         "paint":{"line-opacity":0.5,"line-width":{"stops":[[0,1],[10,3]]}}},
        {"id":"b","type":"line","source":"s","filter":["has","x"]},
        {"id":"c","type":"line","source":"s","filter":["==",["length",["string",["get","x"]]],3]}
    ]});
    let layers = run(&["explain", "-"], &input, 0);
    assert_eq!(layers[0]["paint"]["line-opacity"]["execution"], "constant");
    assert_eq!(layers[0]["paint"]["line-width"]["execution"], "interpreted");
    for (i, plan) in ["constant", "compiled", "interpreted"].into_iter().enumerate() {
        let filter = &layers[i]["filter"];
        assert_eq!(filter["execution"], plan);
        assert!(filter.get("backend").is_none());
        assert!(filter.get("instructions").is_none());
    }
}

#[test]
fn validation_reports_errors_and_warnings_separately() {
    assert_eq!(run(&["validate", "-"], &json!({}), 1)[0]["code"], "Version");
    let input = json!({"version":8,"sources":{"x":{"type":"geojson","data":"x"}},"layers":[]});
    assert_eq!(run(&["lint", "-"], &input, 0)[0]["code"], "UnusedSource");
    assert_eq!(run(&["validate", "-"], &input, 0), json!([]));

    let lint_input = json!({
        "version": 8,
        "id": "demo",
        "sources": {
            "g": {"type": "geojson", "data": "x", "typo": 1},
            "v": {"type": "vector", "tiles": ["local"], "promoteId": 42}
        },
        "layers": [
            {"id": "a", "type": "circle", "source": "g"},
            {"id": "b", "type": "line", "source": "v", "source-layer": "roads"}
        ]
    });
    assert_eq!(run(&["validate", "-"], &lint_input, 0), json!([]));
    let findings = run(&["lint", "-"], &lint_input, 0);
    let items: Vec<_> = findings
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["path"].as_str().unwrap(), d["code"].as_str().unwrap()))
        .collect();
    assert!(items.contains(&("id", "UnknownProperty")));
    assert!(items.contains(&(r#"sources["g"].typo"#, "UnknownProperty")));
    assert!(items.contains(&(r#"sources["v"].promoteId"#, "PropertyType")));
}

#[test]
fn analysis_and_optimization_commands_accept_stdin() {
    let input = json!({"version":8,"sources":{"m":{"type":"vector","url":"m.json"}},"layers":[
        {"id":"road","source":"m","source-layer":"ways","minzoom":10,"type":"line","paint":{"line-width":["get","w"],"line-opacity":["+",0.3,0.2]}}
    ]});
    assert_eq!(run(&["inspect", "-"], &input, 0)["layers"][0]["id"], "road");
    assert_eq!(
        run(&["explain", "-", "--layer", "road"], &input, 0)[0]["paint"]["line-width"]["properties"],
        json!(["w"])
    );
    assert_eq!(run(&["requirements", "-", "--zoom", "9"], &input, 0), json!([]));
    assert_eq!(run(&["requirements", "-", "--zoom", "10"], &input, 0)[0]["properties"], json!(["w"]));
    assert_eq!(run(&["optimize", "-"], &input, 0)["layers"][0]["paint"]["line-opacity"], json!(["literal", 0.5]));
    run(&["explain", "-", "--layer", "missing"], &input, 2);
    run(&["requirements", "-", "--zoom", "NaN"], &input, 2);
}

#[test]
fn optimize_does_not_overwrite_existing_files() {
    let path = std::env::temp_dir().join(format!("ml-style-{}-existing.json", std::process::id()));
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(b"existing").unwrap();
    drop(file);
    run(&["optimize", "-", "-o", path.to_str().unwrap()], &json!({"layers":[]}), 2);
    assert_eq!(std::fs::read(&path).unwrap(), b"existing");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn optimize_prunes_only_with_explicit_flag() {
    let input = json!({"layers":[{"type":"line","filter":["==","k","a"],
        "paint":{"line-width":["match",["get","k"],"b",2,4]}}]});
    assert_eq!(run(&["optimize", "-"], &input, 0), input);
    let result = run(&["optimize", "-", "--prune-by-filter"], &input, 0);
    assert_eq!(result["layers"][0]["paint"]["line-width"], json!(["literal", 4]));
}

#[test]
fn migration_writes_only_style_json_to_stdout() {
    let input = json!({"layers":[{"type":"line","filter":["==","class","road"]}]});
    let output = run(&["migrate", "-"], &input, 0);
    assert_eq!(output["layers"][0]["filter"], json!(["==", ["get", "class"], "road"]));
    assert_eq!(run(&["migrate", "-"], &output, 0), output);
}

#[test]
fn requirements_separate_tile_and_display_zoom() {
    let input = json!({"version":8,"sources":{"v":{"type":"vector","url":"v.json","promoteId":"fid"}},"layers":[
        {"id":"road","type":"line","source":"v","source-layer":"roads","minzoom":16,"filter":["<",["zoom"],15]}
    ]});
    assert_eq!(run(&["requirements", "-", "--zoom", "16"], &input, 0), json!([]));
    let out = run(&["requirements", "-", "--filter-zoom", "14", "--zoom", "16"], &input, 0);
    assert_eq!(out[0]["properties"], json!(["fid"]));
    assert_eq!(out[0]["layers"], json!(["road"]));
    assert_eq!(out[0]["zoom_ranges"], json!([[14., 14.0f64.next_up()]]));
    run(&["requirements", "-", "--filter-zoom", "NaN"], &input, 2);
}

#[test]
fn explain_summary_counts_execution_paths_and_interpreted_sites() {
    let input = json!({"version":8,"sources":{"s":{"type":"geojson","data":"x"}},"layers":[
        {"id":"a","type":"line","source":"s","filter":["==",["+",1,1],2],
         "paint":{"line-opacity":0.5,"line-width":{"stops":[[0,1],[10,3]]}}},
        {"id":"b","type":"line","source":"s","filter":["has","x"],"paint":{"line-width":["get","w"]}},
        {"id":"c","type":"line","source":"s","filter":["==",["length",["string",["get","x"]]],3]}
    ]});
    let summary = run(&["explain", "-", "--summary"], &input, 0);
    assert_eq!(summary["layers"], 3);
    assert_eq!(summary["incomplete_layers"], 0);
    assert_eq!(summary["filters"], json!({"constant": 1, "compiled": 1, "interpreted": 1}));
    assert_eq!(summary["paint"], json!({"constant": 1, "compiled": 1, "interpreted": 1}));
    assert_eq!(summary["layout"], json!({"constant": 0, "compiled": 0, "interpreted": 0}));
    assert_eq!(summary["interpreted_sites"], json!(["a/paint/line-width", "c/filter"]));

    let scoped = run(&["explain", "-", "--summary", "--layer", "a"], &input, 0);
    assert_eq!(scoped["layers"], 1);
    assert_eq!(scoped["interpreted_sites"], json!(["a/paint/line-width"]));
    run(&["explain", "-", "--summary", "--layer", "missing"], &input, 2);
}

#[test]
fn eval_filters_and_evaluates_layers_with_features_and_state() {
    let input = json!({
        "version": 8,
        "state": {"scale": {"default": 1}},
        "sources": {"m": {"type": "vector", "url": "m.json"}},
        "layers": [
            {
                "id": "major",
                "type": "line",
                "source": "m",
                "source-layer": "roads",
                "minzoom": 10,
                "filter": ["all", ["==", ["get", "class"], "primary"], ["==", ["geometry-type"], "LineString"]],
                "paint": {
                    "line-width": ["*", ["number", ["get", "w"], 2], ["number", ["global-state", "scale"], 1]],
                    "line-opacity": ["case", ["boolean", ["feature-state", "selected"], false], 1, 0.5]
                }
            },
            {
                "id": "minor",
                "type": "line",
                "source": "m",
                "source-layer": "roads",
                "filter": ["==", ["get", "class"], "path"],
                "paint": {"line-width": 1}
            }
        ]
    });

    // GeoJSON Feature input with geometry type and states.
    let feature = json!({
        "type": "Feature",
        "id": 7,
        "geometry": {"type": "LineString", "coordinates": [[0, 0], [1, 1]]},
        "properties": {"class": "primary", "w": 3}
    });
    let matched = run(
        &[
            "eval",
            "-",
            "--zoom",
            "12",
            "--feature",
            &feature.to_string(),
            "--feature-state",
            r#"{"selected":true}"#,
            "--global-state",
            r#"{"scale":2}"#,
        ],
        &input,
        0,
    );
    assert_eq!(matched.as_array().unwrap().len(), 1);
    assert_eq!(matched[0]["id"], "major");
    assert_eq!(matched[0]["visible"], true);
    assert_eq!(matched[0]["matched"], true);
    assert_eq!(matched[0]["needs_geometry"], false);
    assert_eq!(matched[0]["paint"]["line-width"], 6.0);
    assert_eq!(matched[0]["paint"]["line-opacity"], 1.0);

    // Explicit --layer reports hidden or unmatched layers too.
    let hidden = run(&["eval", "-", "--zoom", "8", "--layer", "major", "--feature", r#"{"class":"other"}"#], &input, 0);
    assert_eq!(hidden[0]["visible"], false);
    assert_eq!(hidden[0]["matched"], false);

    // Bare properties object and @FILE input.
    let path = std::env::temp_dir().join(format!("ml-style-{}-feature.json", std::process::id()));
    std::fs::write(&path, r#"{"class":"path"}"#).unwrap();
    let from_file = run(&["eval", "-", "--zoom", "12", "--feature", &format!("@{}", path.display())], &input, 0);
    std::fs::remove_file(&path).unwrap();
    assert_eq!(from_file.as_array().unwrap().len(), 1);
    assert_eq!(from_file[0]["id"], "minor");
    assert_eq!(from_file[0]["paint"]["line-width"], 1.0);

    // Error cases: missing --zoom, invalid zoom, bad feature JSON, missing layer.
    run(&["eval", "-"], &input, 2);
    run(&["eval", "-", "--zoom", "NaN"], &input, 2);
    run(&["eval", "-", "--zoom", "12", "--feature", "[]"], &input, 2);
    run(&["eval", "-", "--zoom", "12", "--layer", "missing"], &input, 2);
}

#[test]
fn lint_cli_warns_on_unknown_root_fields_without_failing_validate() {
    let input = json!({"version":8,"extraRoot":true,"sources":{},"layers":[]});
    assert_eq!(run(&["validate", "-"], &input, 0), json!([]));
    let warnings = run(&["lint", "-"], &input, 0);
    assert_eq!(warnings[0]["severity"], "Warning");
    assert_eq!(warnings[0]["code"], "UnknownProperty");
    assert_eq!(warnings[0]["path"], "extraRoot");
}
