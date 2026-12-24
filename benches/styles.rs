//! Exercise filters and paint independently on synthetic features or an MVT.
#[path = "support/gsi.rs"]
mod gsi;
#[path = "support/mvt.rs"]
mod mvt;
#[path = "support/style_runner.rs"]
mod style_runner;
#[path = "support/timing.rs"]
mod timing;

use ml_style_vm::GeometryType;
use ml_style_vm::{
    EvalContext, Expression, Feature, Properties, Value,
    plan::FilterPlan,
    style::{LayerType, Paint, Style},
};
use serde_json::json;
use std::{collections::BTreeMap, hint::black_box};
use timing::{now, report};

fn features() -> Vec<Feature> {
    ["primary", "motorway", "secondary", "service", "path", "rail", "waterway", "residential"]
        .into_iter()
        .enumerate()
        .map(|(i, class)| {
            let Value::Object(props) = Value::from_json(&json!({
                "class": class, "subclass": class, "rank": i, "layer": i % 3,
                "vt_code": ([5321, 5322, 5301, 5302, 2701, 2801, 8103, 2703][i]),
                "vt_width": i+1, "ele": i*25, "name": "Example"
            })) else {
                unreachable!()
            };
            Feature::new(Properties::Object(props)).with_geometry_type(GeometryType::LineString)
        })
        .collect()
}

fn predicate(e: &Expression, ctx: &mut EvalContext) -> bool {
    matches!(e.evaluate(ctx), Value::Bool(true))
}

// Preserve the same output order for comparison, including unsupported inputs.
fn compare<T: PartialEq + std::fmt::Debug, const N: usize>(
    label: &str,
    names: [&str; N],
    mut run: impl FnMut(usize, &mut Vec<T>) -> usize,
) {
    let mut reference = Vec::new();
    run(0, &mut reference);
    if reference.is_empty() {
        report(&format!("  {label}: no cases"));
        return;
    }
    let mut output = Vec::with_capacity(reference.len());
    let mut hits = [0; N];
    for mode in 1..N {
        output.clear();
        hits[mode] = run(mode, &mut output);
        assert_eq!(reference.len(), output.len());
        for (i, (a, b)) in reference.iter().zip(&output).enumerate() {
            assert_eq!(a, b, "{label} {} at index {i}", names[mode]);
        }
    }
    let repeats = 16384usize.div_ceil(reference.len());
    let mut rounds = [[0.; N]; 9];
    for (round, times) in rounds.iter_mut().enumerate() {
        for j in 0..N {
            let mode = (round + j) % N;
            let start = now();
            for _ in 0..repeats {
                output.clear();
                black_box(run(mode, &mut output));
                black_box(&output);
            }
            times[mode] = now() - start;
        }
    }
    let ns: [f64; N] = std::array::from_fn(|mode| {
        let mut t = rounds.map(|times| times[mode]);
        t.sort_unstable_by(f64::total_cmp);
        t[4] * 1e6 / (repeats * reference.len()) as f64
    });
    for mode in 1..N {
        report(&format!(
            "  {label}: {:.1} ns single, {:.1} ns {}, {}/{} results via this path",
            ns[0],
            ns[mode],
            names[mode],
            hits[mode],
            reference.len()
        ));
    }
}

fn compare_filters<'a>(
    label: &str,
    doc: &Style,
    sources: impl Iterator<Item = (Vec<(f64, &'a Feature)>, Vec<std::sync::Arc<Expression>>)>,
) {
    let groups: Vec<_> = sources
        .map(|(inputs, filters)| {
            let plan = FilterPlan::new(&filters);
            (inputs, filters, plan)
        })
        .collect();
    compare(label, ["single", "planned"], |mode, out| {
        let mut hits = 0;
        for (inputs, filters, plan) in &groups {
            for &(zoom, feature) in inputs {
                let mut ctx = EvalContext::default().with_feature(feature);
                ctx.set_zoom(zoom);
                ctx = ctx.with_global_state(doc.global_state().clone());

                if mode == 1 {
                    let start = out.len();
                    out.resize(start + filters.len(), false);
                    hits += plan.evaluate(&ctx, &mut out[start..]).unwrap().decided_without_evaluation;
                    continue;
                }
                out.extend(filters[..].iter().map(|f| predicate(f, &mut ctx)));
            }
        }
        hits
    });
}

fn measure(input: &[u8], tile: Option<&mvt::Input>) {
    let style: serde_json::Value = serde_json::from_slice(input).unwrap();
    assert!(style["layers"].as_array().is_some_and(|v| !v.is_empty()));
    drop(Style::parse_lenient(style.clone()));
    let mut times = [0.; 9];
    for t in &mut times {
        let input = style.clone();
        let start = now();
        let parsed = Style::parse_lenient(input);
        *t = now() - start;
        black_box(parsed);
    }
    let doc = Style::parse_lenient(style);
    times.sort_unstable_by(f64::total_cmp);
    report(&format!("  {} layers, Style::parse_lenient {:.1} us", doc.layers().len(), times[4] * 1000.));
    let data = features();
    let contexts = |name: Option<&str>| -> Vec<_> {
        if let Some(t) = tile {
            name.and_then(|n| t.layers.get(n)).into_iter().flatten().map(|feature| (t.zoom, feature)).collect()
        } else {
            [6., 10., 14., 16.].into_iter().flat_map(|zoom| data.iter().map(move |feature| (zoom, feature))).collect()
        }
    };
    let selected = |l: &ml_style_vm::style::Layer| {
        tile.is_none_or(|t| {
            l.source() == Some(t.source.as_str())
                && l.min_zoom() <= t.zoom
                && t.zoom < l.max_zoom()
                && l.source_layer().is_some_and(|k| t.layers.contains_key(k))
        })
    };
    if let Some(t) = tile {
        assert!(doc.layers().iter().any(selected), "No matching style layers for the tile source and zoom");
        report(&format!(
            "  MVT {} at zoom {}, {} features",
            t.source,
            t.zoom,
            t.layers.values().map(Vec::len).sum::<usize>()
        ));
    }
    let mut sources = BTreeMap::new();
    for l in doc.layers().iter().filter(|l| selected(l)) {
        if let Some(f) = l.filter()
            && (tile.is_none() || !f.needs_geometry())
        {
            sources.entry((l.source(), l.source_layer())).or_insert_with(Vec::new).push(f.clone());
        }
    }
    if let Some(tile) = tile {
        for ((_, name), filters) in &sources {
            let Some(name) = name.as_deref() else { continue };
            let features = &tile.layers[name];
            let plan = FilterPlan::new(filters);
            let width = filters.len();
            let mut ctx = EvalContext::default();
            ctx.set_zoom(tile.zoom);
            ctx = ctx.with_global_state(doc.global_state().clone());

            let mut scan = plan.scan(ctx.environment());
            compare(&format!("filter plan {name}"), ["single", "many", "reused scan"], |mode, out| {
                out.resize(features.len() * width, false);
                if mode == 2 {
                    return scan.evaluate_many(features, out).unwrap().copied_rows * width;
                }
                if mode == 1 {
                    return plan.evaluate_many(&ctx, features, out).unwrap().copied_rows * width;
                }
                for (feature, row) in features.iter().zip(out.chunks_exact_mut(width)) {
                    ctx.set_feature(feature);
                    plan.evaluate(&ctx, row).unwrap();
                }
                0
            });
        }
    }
    let groups = sources.into_iter().map(|((_, name), filters)| (contexts(name), filters));
    compare_filters("filter", &doc, groups);
    if tile.is_none() {
        gsi::measure(&doc);
    }
    use Paint::*;
    let mut by_layer = BTreeMap::new();
    for l in doc.layers().iter().filter(|l| l.layer_type() == &LayerType::Line && selected(l)) {
        let props = [LineOpacity, LineWidth, LineGapWidth, LineOffset, LineBlur].map(|k| l.paint(k));
        if tile.is_some() && (props.iter().any(|p| p.needs_geometry()) || l.paint(LineColor).needs_geometry()) {
            continue;
        }
        if props.iter().all(|p| p.is_feature_constant()) && l.paint(LineColor).is_feature_constant() {
            continue;
        }
        let plan =
            l.try_property_plan([LineOpacity, LineWidth, LineGapWidth, LineOffset, LineBlur, LineColor]).unwrap();
        let name = tile.and(l.source_layer());
        by_layer.entry(name).or_insert_with(Vec::new).push((props, l.paint(LineColor), plan));
    }
    let lines: Vec<_> = by_layer
        .into_iter()
        .map(|(name, programs)| {
            let mut inputs = contexts(name);
            inputs.retain(|(_, f)| f.geometry_type == Some(GeometryType::LineString));
            (inputs, programs)
        })
        .collect();
    let zoom = tile.map_or(15.5, |t| t.zoom);
    let widths: Vec<_> = lines
        .iter()
        .flat_map(|(inputs, programs)| {
            programs.iter().filter_map(move |(props, _, _)| {
                let e = props[1].as_expression()?;
                if e.kind() != ml_style_vm::Kind::Composite || inputs.is_empty() {
                    return None;
                }
                Some((inputs, e))
            })
        })
        .collect();
    if !widths.is_empty() {
        let mut plans = widths.iter().map(|(_, e)| e.scan()).collect::<Vec<_>>();
        compare("line-width", ["single", "scan"], |mode, out| {
            let mut ctx = EvalContext::default();
            ctx.set_zoom(zoom);
            ctx = ctx.with_global_state(doc.global_state().clone());

            for ((inputs, expr), plan) in widths.iter().zip(&mut plans) {
                for &(_, feature) in inputs.iter() {
                    ctx.set_feature(feature);
                    let v = if mode == 0 { expr.evaluate(&ctx) } else { plan.evaluate(&ctx) };
                    out.push(v.as_f64().unwrap().to_bits());
                }
            }
            out.len()
        });
    }
    let rgb = |v: &Value| match v {
        Value::Color(c) => c.rgba(),
        _ => panic!("expected color"),
    };
    compare("six line properties", ["single", "property scan"], |mode, out| {
        for (inputs, programs) in &lines {
            for (props, color, plan) in programs {
                let mut scan = None;
                let mut current = None;
                for &(z, f) in inputs {
                    if mode == 0 {
                        let ctx = EvalContext::at_zoom(z).with_feature(f).with_global_state(doc.global_state().clone());
                        out.push((
                            props.map(|p| p.evaluate(&ctx).as_f64().unwrap().to_bits()),
                            rgb(&color.evaluate(&ctx)),
                        ));
                    } else {
                        if current != Some(z) {
                            current = Some(z);
                            scan = Some(plan.scan(
                                &ml_style_vm::Environment::at_zoom(z).with_global_state(doc.global_state().clone()),
                            ));
                        }
                        let row = scan.as_mut().unwrap().evaluate(f).unwrap();
                        out.push((std::array::from_fn(|i| row[i].as_f64().unwrap().to_bits()), rgb(&row[5])));
                    }
                }
            }
        }
        out.len()
    });
}

fn main() {
    style_runner::run();
}
