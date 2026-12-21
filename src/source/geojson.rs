//! GeoJSON source options and expressions evaluated by the data provider.

use crate::{Dependencies, Expression, Object, ParseError, create, value::js_round};
use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::{Map, Value as Json, json};

/// GeoJSON data and its processing options.
#[derive(Debug)]
#[non_exhaustive]
pub struct GeoJsonSource {
    /// A URL or an inline GeoJSON document.
    pub data: Json,
    /// Options for tiling, filtering and clustering.
    pub options: GeoJsonOptions,
}

impl GeoJsonSource {
    pub(super) fn parse(mut fields: Map<String, Json>) -> Self {
        let data = fields.remove("data").unwrap_or_default();
        let options = GeoJsonOptions::from_json(&Json::Object(fields));
        Self { data, options }
    }
}

/// Buffer and simplification distances are measured in pixels on a 512 px tile.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct GeoJsonOptions {
    /// Raw attribution text, including empty strings and any HTML markup.
    /// The host must sanitize untrusted markup before rendering it as HTML.
    pub attribution: Option<String>,
    /// Highest zoom used to generate tiles.
    pub max_zoom: f64,
    /// Tile buffer in pixels.
    pub buffer: f64,
    /// Simplification tolerance in pixels.
    pub tolerance: f64,
    /// Assign identifiers from feature order.
    pub generate_id: bool,
    /// Name of the property used as the feature ID during GeoJSON evaluation.
    /// Only the string form of `promoteId` is used for GeoJSON.
    pub promote_id: Option<String>,
    /// Compute distances along lines for line gradients.
    pub line_metrics: bool,
    /// Present when the style enables clustering.
    pub cluster: Option<ClusterOptions>,
    /// Evaluated at zoom zero against each feature's properties and ID.
    pub filter: Option<Arc<Expression>>,
}

impl GeoJsonOptions {
    /// Parse source options independently of the potentially large `data` field.
    /// Invalid filters are omitted. Use [crate::style::validate] for diagnostics.
    /// As in GL JS, the filter and cluster expressions read `global-state` as null,
    /// ignoring the style's declared defaults and any state in the evaluation context.
    pub fn from_json(source: &Json) -> Self {
        Self::compile(source, &mut |_, _| {})
    }

    pub(crate) fn compile(source: &Json, report: &mut dyn FnMut(String, String)) -> Self {
        let filter = source.get("filter").and_then(|v| match source_filter(v) {
            Ok(expression) => Some(Arc::new(expression)),
            Err(errors) => {
                for e in errors {
                    report(format!("filter{}", e.path), e.message);
                }
                None
            }
        });
        let max_zoom = source["maxzoom"].as_f64().unwrap_or(18.0);
        let mut cluster = (source["cluster"] == true).then(|| ClusterOptions::parse(source, max_zoom));
        if let Some(cluster) = &mut cluster
            && let Some(properties) = source.get("clusterProperties")
        {
            if let Some(entries) = properties.as_object() {
                let mut compiled = Vec::new();
                for (name, definition) in entries {
                    if definition.as_array().is_some_and(|pair| pair.len() > 2) {
                        report(format!("clusterProperties[{name:?}]"), "Expected [reducer, mapper].".into());
                    }
                    match cluster_property(name, definition) {
                        Ok(property) => compiled.push(property),
                        Err(errors) => {
                            for e in errors {
                                report(format!("clusterProperties[{name:?}]{}", e.path), e.message);
                            }
                        }
                    }
                }
                cluster.properties = compiled.into();
            } else {
                report("clusterProperties".into(), "Expected an object of cluster properties.".into());
            }
        }
        Self {
            max_zoom,
            buffer: source["buffer"].as_f64().unwrap_or(128.0),
            tolerance: source["tolerance"].as_f64().unwrap_or(0.375),
            attribution: source["attribution"].as_str().map(str::to_owned),
            generate_id: source["generateId"] == true,
            promote_id: source["promoteId"].as_str().map(str::to_owned),
            line_metrics: source["lineMetrics"] == true,
            cluster,
            filter,
        }
    }
}

// GL JS evaluates GeoJSON source filters and cluster expressions in the worker
// with only `zoom` (and `accumulated`) in the globals, so `global-state` reads null.
// An empty bound state overrides both the context's state and the declared defaults.
fn without_global_state(expr: &mut Expression) {
    if expr.dependencies().contains(Dependencies::GLOBAL_STATE) {
        expr.global_state = Some(Arc::new(Object::default()));
    }
}

// Source filters use boolean expressions, not legacy layer filter syntax.
fn source_filter(input: &Json) -> Result<Expression, Vec<ParseError>> {
    if !input.is_boolean() && !input.is_array() {
        return Err(vec![ParseError {
            path: String::new(),
            message: "Expected a boolean or a filter expression.".into(),
        }]);
    }
    create(input, &json!({"type": "boolean"}), None, false)
        .and_then(|mut expr| {
            let deps = expr.dependencies();
            if deps.intersects(Dependencies::CAMERA_FILTER_INPUTS | Dependencies::FEATURE_STATE) {
                let message = if deps.contains(Dependencies::FEATURE_STATE) {
                    "GeoJSON filters cannot use feature-state."
                } else {
                    crate::CAMERA_FILTER_ERROR
                };
                return Err(vec![ParseError { path: String::new(), message: message.into() }]);
            }
            without_global_state(&mut expr);
            Ok(expr)
        })
        .map_err(|mut errors| {
            if crate::check_expression_depth(input).is_ok()
                && crate::filter::is_legacy(input)
                && let Some(first) = errors.first_mut()
            {
                first
                    .message
                    .push_str(r#" GeoJSON filters use expression syntax. Use ["get", "key"] to read a property."#);
            }
            errors
        })
}

/// A compiled `clusterProperties` entry.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ClusterProperty {
    /// Output property name written onto clustered features.
    pub name: Arc<str>,
    /// Expression evaluated on each input feature to produce its mapped value.
    pub map: Expression,
    /// Expression combining `["accumulated"]` with the next mapped property value.
    pub reduce: Expression,
}

/// Parameters for grouping nearby points.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct ClusterOptions {
    /// Highest zoom at which to cluster.
    pub max_zoom: u8,
    /// Minimum number of points in a cluster.
    pub min_points: u32,
    /// Clustering radius in pixels.
    pub radius: f64,
    /// Compiled `clusterProperties` entries in style declaration order.
    pub properties: Arc<[ClusterProperty]>,
}

impl ClusterOptions {
    fn parse(source: &Json, source_max_zoom: f64) -> Self {
        // Explicit zero selects the default for these cluster options.
        let nonzero = |key: &str| source[key].as_f64().filter(|&value| value != 0.0);
        let max_zoom = nonzero("clusterMaxZoom").map_or(source_max_zoom - 1.0, js_round);
        Self {
            max_zoom: max_zoom.clamp(0.0, 30.0) as u8,
            min_points: nonzero("clusterMinPoints").unwrap_or(2.0).max(2.0) as u32,
            radius: nonzero("clusterRadius").unwrap_or(50.0),
            properties: Arc::default(),
        }
    }
}

// The style writes [reduce, map]. A string reducer is shorthand for combining
// the accumulated value with the mapped property of the next feature.
fn cluster_property(name: &str, definition: &Json) -> Result<ClusterProperty, Vec<ParseError>> {
    let Some([reducer, mapper, ..]) = definition.as_array().map(Vec::as_slice) else {
        return Err(vec![ParseError { path: String::new(), message: "Expected [reducer, mapper].".into() }]);
    };
    let expanded;
    let shorthand = reducer.is_string();
    let reducer = if let Json::String(operator) = reducer {
        expanded = json!([operator, ["accumulated"], ["get", name]]);
        &expanded
    } else {
        reducer
    };
    let mut errors = Vec::new();
    let mut compile = |input: &Json, index: usize| {
        let expression = create(input, &Json::Null, None, false)
            .map(|mut expr| {
                without_global_state(&mut expr);
                expr
            })
            .map_err(|issues| {
                for mut e in issues {
                    // A shorthand operator has no child positions in the source.
                    if index == 0 && shorthand {
                        e.path.clear();
                    }
                    e.path.insert_str(0, &format!("[{index}]"));
                    errors.push(e);
                }
            })?;
        if expression.dependencies().intersects(Dependencies::CAMERA_FILTER_INPUTS) {
            errors.push(ParseError { path: format!("[{index}]"), message: crate::CAMERA_FILTER_ERROR.into() });
            return Err(());
        }
        if expression.dependencies().intersects(Dependencies::ZOOM | Dependencies::FEATURE_STATE) {
            errors.push(ParseError {
                path: format!("[{index}]"),
                message:
                    r#"Cluster properties cannot use "zoom" or "feature-state". Use source feature properties instead."#
                        .into(),
            });
            return Err(());
        }
        Ok(expression)
    };
    match (compile(reducer, 0), compile(mapper, 1)) {
        (Ok(reduce), Ok(map)) => Ok(ClusterProperty { name: Arc::from(name), map, reduce }),
        _ => Err(errors),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cluster_zoom_uses_the_source_default_or_rounds_the_override() {
        for (specified, expected) in [(0., 8), (3.5, 4), (-1., 0), (32., 30)] {
            let options = GeoJsonOptions::from_json(&json!({
                "cluster":true, "maxzoom":9, "clusterMaxZoom":specified, "clusterMinPoints":1
            }));
            let cluster = options.cluster.unwrap();
            assert_eq!((cluster.max_zoom, cluster.min_points), (expected, 2));
        }
    }

    #[test]
    fn invalid_cluster_entries_do_not_discard_valid_neighbors() {
        let options = GeoJsonOptions::from_json(&json!({
            "cluster": true,
            "clusterProperties": {
                "sum": ["+", ["get", "count"]],
                "short": ["+"],
                "bad": ["unknown", 1],
                "peak": [["max", ["accumulated"], ["get", "peak"]], 3]
            }
        }));
        let cluster = options.cluster.unwrap();
        let names: Vec<_> = cluster.properties.iter().map(|p| p.name.as_ref()).collect();
        assert_eq!(names, ["sum", "peak"]);
        assert_eq!(cluster.properties[1].map.evaluate(&crate::EvalContext::default()).as_f64(), Some(3.0));
    }
}

#[cfg(feature = "archive")]
record!(GeoJsonSource { data, options });

#[cfg(feature = "archive")]
record!(GeoJsonOptions {
    max_zoom,
    buffer,
    tolerance,
    generate_id,
    promote_id,
    line_metrics,
    cluster,
    filter,
    attribution
});

#[cfg(feature = "archive")]
record!(ClusterProperty { name, map, reduce });

#[cfg(feature = "archive")]
record!(ClusterOptions { max_zoom, min_points, radius, properties });
