//! Offline checks for document structure and the declarations used by this evaluator.
use alloc::string::String;
use alloc::vec::Vec;
mod document;
mod filter;
mod legacy;
mod literals;

// Legacy functions permit equal adjacent inputs. Expression stops are stricter.
pub(super) fn descending_stop(previous: Option<f64>, current: f64) -> bool {
    previous.is_some_and(|prev| current < prev)
}

use super::{CompiledStyle, Layer, LayerCompiler, LayerType, inherited};
use crate::source::GeoJsonOptions;
use crate::sync::LazyLock;
use crate::{Node, Value, spec::violated_limit};
use alloc::collections::BTreeSet;
pub(super) use literals::spec as property_spec;
use serde_json::Value as J;

// `FromStr` for `Value` is compiled once in serde_json, so applications that parse
// styles the same way share the parser. A generic `from_slice` adds another copy.
static RULES: LazyLock<J> = LazyLock::new(|| include_str!("rules.json").parse().expect("generated rules"));

fn known_source(kind: &str) -> bool {
    matches!(kind, "vector" | "raster" | "raster-dem" | "geojson" | "image" | "video")
}

pub(super) fn paint_transition(ty: &str, name: &str) -> bool {
    name.strip_suffix("-transition").is_some_and(|base| RULES[format!("paint_{ty}")][base]["transition"] == true)
}

pub(super) fn paint_literal_in_range(ty: &str, name: &str, value: &J) -> bool {
    value[0] != "literal"
        || value[1].as_f64().is_none_or(|n| violated_limit(&RULES[format!("paint_{ty}")][name], n).is_none())
}

/// Errors identify invalid input. Warnings identify compatibility or usage issues.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Severity {
    /// Prevents strict document parsing.
    Error,
    /// Advisory finding that permits strict parsing.
    Warning,
}

/// Match on this category instead of parsing diagnostic messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum DiagnosticCode {
    /// Malformed style structure.
    Structure,
    /// Unsupported style version.
    Version,
    /// Repeated layer ID.
    DuplicateLayer,
    /// Invalid layer reference.
    InvalidReference,
    /// Missing source declaration.
    UnknownSource,
    /// Incompatible source type.
    SourceType,
    /// Unsupported style construct.
    Unsupported,
    /// Invalid zoom bounds.
    ZoomRange,
    /// Incorrect property type.
    PropertyType,
    /// Property value outside its allowed range.
    PropertyRange,
    /// Unmet property prerequisite.
    Requires,
    /// Expression compilation failed.
    Compilation,
    /// Legacy function syntax.
    LegacyFunction,
    /// Declaration preserved because migration could change its meaning.
    MigrationSkipped,
    /// Source unused by layers.
    UnusedSource,
    /// Filter that cannot match.
    ImpossibleFilter,
    /// Filter with a redundant condition.
    RedundantFilter,
    /// Unknown field in a closed style section (`$root`, `transition`, or a non-tiled source).
    ///
    /// Top-level root fields use the key name directly (for example `"id"`), while nested
    /// closed sections use `"transition.<field>"` or `"sources[\"<id>\"].<field>"`.
    UnknownProperty,
}

/// One finding in the original style JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Diagnostic {
    /// Effect on strict parsing.
    pub severity: Severity,
    /// Machine-readable category.
    pub code: DiagnosticCode,
    /// Location from the document root, including any expression argument index.
    pub path: String,
    /// Description of the finding.
    pub message: String,
}

/// Check document structure, source references, layer declarations and compilation.
///
/// This covers a subset of v8. Legacy functions, unmet property requirements
/// and unsupported features may produce warnings. The check does not fetch
/// resources, inspect tile schemas or evaluate dynamic expressions on features.
///
/// ```
/// use ml_style_vm::style::{validate, DiagnosticCode, Severity};
/// let style = serde_json::json!({"version":8,"sources":{},"layers":[
///     {"id":"roads","type":"line","source":"missing"}
/// ]});
/// let issues = validate(&style);
/// assert_eq!(issues[0].severity, Severity::Error);
/// assert_eq!(issues[0].code, DiagnosticCode::UnknownSource);
/// assert_eq!(issues[0].path, "layers[0].source");
/// ```
pub fn validate(style: &J) -> Vec<Diagnostic> {
    check(style, false).1
}

/// Run validation and warn about unused sources, invalid constant layer
/// expression results and filters that are constant or impossible across all zooms.
/// Also report empty zoom ranges, missing tile templates, unusable source
/// references, ignored IDs and malformed state declarations.
pub fn lint(style: &J) -> Vec<Diagnostic> {
    check(style, true).1
}

use DiagnosticCode::*;

struct Report {
    diagnostics: Vec<Diagnostic>,
    lint: bool,
}

impl Report {
    #[cold]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn error(&mut self, code: DiagnosticCode, path: impl Into<String>, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Error,
            code,
            path: path.into(),
            message: message.into(),
        });
    }
    #[cold]
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn warn(&mut self, code: DiagnosticCode, path: impl Into<String>, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic {
            severity: Severity::Warning,
            code,
            path: path.into(),
            message: message.into(),
        });
    }

    fn geojson_options(&mut self, id: &str, source: &J) -> GeoJsonOptions {
        GeoJsonOptions::compile(source, &mut |field, message| {
            self.error(Compilation, format!("sources[{id:?}].{field}"), message);
        })
    }

    fn source(&mut self, id: &str, source: &J) {
        let path = format!("sources[{id:?}]");
        let Some(ty) = source["type"].as_str() else {
            self.error(SourceType, format!("{path}.type"), "Expected a source type.");
            return;
        };
        // Host-defined sources have their own schema and layer compatibility rules.
        if !known_source(ty) {
            return;
        }
        document::fields(self, source, &format!("source_{}", ty.replace('-', "_")), &path);
        if matches!(ty, "vector" | "raster" | "raster-dem" | "geojson") {
            let [min, max] = ["minzoom", "maxzoom"].map(|field| {
                let value = source.get(field)?;
                if !value.is_number() {
                    self.error(ZoomRange, format!("{path}.{field}"), "Expected a numeric zoom.");
                    return None;
                }
                document::number(self, value, || format!("{path}.{field}"))
            });
            if let (Some(min), Some(max)) = (min, max)
                && self.lint
                && min > max
            {
                self.warn(ZoomRange, format!("{path}.maxzoom"), "Source maxzoom must be at least minzoom.");
            }
        }
        let urls = |v: &J| v.as_array().is_some_and(|a| a.iter().all(J::is_string));
        match ty {
            "vector" | "raster" | "raster-dem" => {
                if ty == "raster-dem" && source["encoding"] != "custom" {
                    for key in ["redFactor", "greenFactor", "blueFactor", "baseShift"] {
                        if source.get(key).is_some() {
                            self.error(
                                Structure,
                                format!("{path}.{key}"),
                                "This parameter requires custom DEM encoding.",
                            );
                        }
                    }
                }
                if source.get("url").is_some_and(|v| !v.is_string()) {
                    self.error(Structure, format!("{path}.url"), "Expected a TileJSON URL.");
                }
                if source.get("tiles").is_some_and(|v| !urls(v)) {
                    self.error(Structure, format!("{path}.tiles"), "Expected an array of tile URLs.");
                }
                if self.lint {
                    match source.get("tiles") {
                        Some(tiles) if tiles.as_array().is_some_and(Vec::is_empty) => {
                            self.warn(Structure, format!("{path}.tiles"), "The tile template list is empty.");
                        }
                        None if source.get("url").is_none() => {
                            self.warn(Structure, path, "No TileJSON URL or tile templates provided.");
                        }
                        _ => {}
                    }
                }
            }
            "geojson" => {
                if !source["data"].is_object() && !source["data"].is_string() {
                    self.error(Structure, format!("{path}.data"), "Expected a GeoJSON object or URL.");
                }
            }
            "image" | "video" => {
                if ty == "video" {
                    self.warn(Unsupported, format!("{path}.type"), "The evaluator does not support video sources.");
                }
                // An image source may start empty and receive its image at runtime.
                if ty == "image" && source.get("url").is_some_and(|v| !v.is_string()) {
                    self.error(Structure, format!("{path}.url"), "Expected an image URL.");
                }
                if ty == "video" && !urls(&source["urls"]) {
                    self.error(Structure, format!("{path}.urls"), "Expected video URLs.");
                }
                let Some(corners) = source["coordinates"].as_array().filter(|a| a.len() == 4) else {
                    self.error(Structure, format!("{path}.coordinates"), "Expected four coordinate pairs.");
                    return;
                };
                for (i, corner) in corners.iter().enumerate() {
                    let Some(pair) = corner.as_array().filter(|p| p.len() == 2) else {
                        self.error(Structure, format!("{path}.coordinates"), "Expected four coordinate pairs.");
                        return;
                    };
                    for (j, value) in pair.iter().enumerate() {
                        document::number(self, value, || format!("{path}.coordinates[{i}][{j}]"));
                    }
                }
            }
            _ => {}
        }
    }

    fn properties(
        &mut self,
        section: &str,
        layer: &J,
        context: &DeclarationContext<'_>,
        program: &Layer,
        selected: Option<&BTreeSet<String>>,
    ) {
        if selected.is_some_and(BTreeSet::is_empty) {
            return;
        }
        let Some(props) = layer.get(section) else { return };
        let Some(map) = props.as_object() else {
            self.error(Structure, format!("{}.{}", context.path, section), "Expected a property object.");
            return;
        };
        let rules = &RULES[format!("{section}_{}", context.ty)];
        let mut check = |key: &str, v: &J| self.property(section, key, v, rules, context, program);
        // Preserve document order on full validation and key order for edits.
        if let Some(keys) = selected {
            for key in keys {
                if let Some(v) = map.get(key) {
                    check(key, v);
                }
            }
        } else {
            for (key, v) in map {
                check(key, v);
            }
        }
    }

    fn raster_resampling(&mut self, context: &DeclarationContext<'_>) {
        if context.ty == "raster"
            && crate::value::json_truthy(&context.paint["resampling"])
            && crate::value::json_truthy(&context.paint["raster-resampling"])
        {
            self.error(
                Structure,
                format!("{}.paint", context.path),
                "Specify only one of resampling and raster-resampling.",
            );
        }
    }

    fn property(
        &mut self,
        section: &str,
        key: &str,
        v: &J,
        rules: &J,
        context: &DeclarationContext<'_>,
        layer: &Layer,
    ) {
        if section == "paint" && paint_transition(context.ty, key) {
            super::root::check_transition(
                v,
                format_args!("{}.paint[{key:?}]", context.path),
                &mut |code, path, message| self.error(code, path, message),
            );
            return;
        }
        let path = || format!("{}.{section}[{key:?}]", context.path);
        if v.is_null() {
            if section == "paint" && literals::spec(context.ty, section, key).is_some() {
                self.error(PropertyType, path(), "Omit the paint property instead of setting it to null.");
            }
            return;
        }
        let expression = crate::is_expression(v);
        if section == "layout" && key == "text-font" {
            if v.is_object() && v["type"] == "identity" {
                self.error(Compilation, path(), "text-font does not support identity functions.");
            } else if expression
                && layer
                    .data
                    .layout
                    .get(key)
                    .and_then(crate::PropertyValue::as_expression)
                    .is_some_and(|e| !font_outputs_defined(&e.expr))
            {
                self.error(Compilation, path(), "All text-font outputs must be literal font lists.");
            }
        }
        if rules[key]["constant"] == true && (expression || v.is_object()) {
            self.error(Compilation, path(), "This property only accepts a literal value.");
            return;
        }
        if section == "layout"
            && expression
            && layer.data.layout.get(key).is_some_and(|p| p.dependencies().contains(crate::Dependencies::FEATURE_STATE))
        {
            self.error(Compilation, path(), "Layout properties cannot use feature-state.");
        }
        if let Some(spec) = literals::spec(context.ty, section, key) {
            if v.is_object() {
                legacy::check(self, spec, &rules[key], v, &path());
            } else if !expression {
                literals::check_value(self, spec, v, path);
            }
        }
        if v.is_object() && (v.get("stops").is_some() || v["type"] == "identity") {
            self.warn(LegacyFunction, path(), "Consider replacing this legacy function with an expression.");
        }
        // Enum membership and finiteness also apply to properties without range rules.
        let rule = &rules[key];
        if !expression {
            if !rule.is_null() {
                literals::check_range(self, rule, v, path);
            }
        } else if self.lint {
            let prop = match section {
                "layout" => layer.data.layout.get(key),
                _ => layer.data.paint.get(key),
            };
            // Inspect the folded node before evaluation substitutes a default.
            if let Some(expr) = prop.and_then(crate::PropertyValue::as_expression)
                && let Node::Literal(value) = &expr.expr.node
            {
                let at = || if v[0] == "literal" { format!("{}[1]", path()) } else { path() };
                literals::lint_constant(self, rule, expr, value, at);
            }
        }
        for req in rule["requires"].as_array().into_iter().flatten() {
            if let Some(reason) = context.unmet(req) {
                self.warn(Requires, path(), reason);
            }
        }
    }
}

// Style Spec outputDefined() checks every possible output, ignoring inputs
// and conditions. Inspect the folded tree and never expand variable bindings.
fn font_outputs_defined(expr: &crate::Expr) -> bool {
    match &expr.node {
        Node::Literal(_) => true,
        Node::Let { result, .. } => font_outputs_defined(result),
        Node::Assertion { args, .. } | Node::Coercion { args, .. } | Node::Coalesce(args) => {
            args.iter().all(font_outputs_defined)
        }
        Node::Case { branches, otherwise } => {
            branches.iter().all(|(_, output)| font_outputs_defined(output)) && font_outputs_defined(otherwise)
        }
        Node::Match { outputs, otherwise, .. } => {
            outputs.iter().all(font_outputs_defined) && font_outputs_defined(otherwise)
        }
        Node::Step { outputs, .. } => outputs.iter().all(font_outputs_defined),
        Node::Interpolate(curve) => curve.outputs.iter().all(font_outputs_defined),
        _ => false,
    }
}

// Format layer indices only when a diagnostic needs a path.
#[derive(Clone, Copy)]
struct LayerPath(usize);

impl core::fmt::Display for LayerPath {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "layers[{}]", self.0)
    }
}

// Only present bounds are checked. A non-numeric JSON value is an invalid bound,
// whereas clearing a bound in LayerEditor removes the declaration entirely.
pub(super) fn check_layer_zoom(index: usize, key: &str, value: Option<f64>) -> Result<(), Diagnostic> {
    if value.is_some_and(|z| (0.0..=24.0).contains(&z)) {
        return Ok(());
    }
    Err(Diagnostic {
        severity: Severity::Error,
        code: ZoomRange,
        path: format!("layers[{index}].{key}"),
        message: "Expected a zoom from 0 to 24.".into(),
    })
}

struct DeclarationContext<'a> {
    path: LayerPath,
    ty: &'a str,
    source: &'a J,
    layout: &'a J,
    paint: &'a J,
}
impl DeclarationContext<'_> {
    fn unmet(&self, req: &J) -> Option<String> {
        let prop = |name: &str| self.layout.get(name).or_else(|| self.paint.get(name)).filter(|v| !v.is_null());
        if let Some(key) = req.as_str() {
            return prop(key).is_none().then(|| format!("Requires {key:?}."));
        }
        if let Some(key) = req["!"].as_str() {
            return prop(key).is_some().then(|| format!("Conflicts with {key:?}."));
        }
        if let Some(ty) = req["source"].as_str() {
            let fields = req["has"].as_object()?;
            return (self.source["type"] != ty || fields.iter().any(|(key, v)| self.source[key] != *v))
                .then(|| format!("Requires a {ty} source with {}.", req["has"]));
        }
        let (key, expected) = req.as_object()?.iter().next()?;
        let actual = prop(key).or_else(|| {
            literals::spec(self.ty, "layout", key).or_else(|| literals::spec(self.ty, "paint", key))?.default_json()
        })?;
        if actual.is_array() || actual.is_object() || actual == "auto" {
            return None;
        }
        let ok = expected.as_array().map_or(actual == expected, |values| values.contains(actual));
        (!ok).then(|| format!("Requires {key:?} to match {expected}."))
    }
}

impl Report {
    fn legacy_filter(&mut self, path: LayerPath, layer: &J) {
        if let Some(value) = layer.get("filter")
            && crate::check_expression_depth(value).is_ok()
            && crate::filter::is_legacy(value)
        {
            filter::check(self, value, &format!("{path}.filter"));
        }
    }

    fn filter_state(&mut self, path: LayerPath, layer: &J, program: &Layer) {
        if layer.get("filter").is_some()
            && program.filter().is_some_and(|e| e.dependencies().contains(crate::Dependencies::FEATURE_STATE))
        {
            self.error(Compilation, format!("{path}.filter"), "Layer filters cannot use feature-state.");
        }
    }
}

// Existing layers keep their source and type.
// Only validate the fields touched by this batch so pre-existing lenient fallbacks
// on unrelated properties do not reject an otherwise valid edit.
pub(super) fn check_edit(
    index: usize,
    layer: &J,
    program: &Layer,
    touched: &super::edits::Touched,
    errors: &mut Vec<Diagnostic>,
) {
    let path = LayerPath(index);
    let mut out = Report { diagnostics: Vec::new(), lint: false };
    if touched.filter {
        out.legacy_filter(path, layer);
        out.filter_state(path, layer, program);
    }
    let ty = program.layer_type().name();
    let context = DeclarationContext {
        path,
        ty,
        source: &J::Null,
        layout: layer.get("layout").unwrap_or(&J::Null),
        paint: layer.get("paint").unwrap_or(&J::Null),
    };
    out.properties("layout", layer, &context, program, Some(&touched.layout));
    out.properties("paint", layer, &context, program, Some(&touched.paint));
    if touched.paint.contains("resampling") || touched.paint.contains("raster-resampling") {
        out.raster_resampling(&context);
    }
    errors.extend(out.diagnostics.into_iter().filter(|d| d.severity == Severity::Error));
}

pub(crate) fn check_source(id: &str, source: &J) -> Result<Option<GeoJsonOptions>, crate::Errors<Diagnostic>> {
    let mut out = Report { diagnostics: Vec::new(), lint: false };
    out.source(id, source);
    // As in a full style, report structural errors before expression errors.
    let options = (source["type"] == "geojson").then(|| out.geojson_options(id, source));
    if out.diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return Err(out.diagnostics.into());
    }
    Ok(options)
}

pub(super) fn check(style: &J, lint: bool) -> (CompiledStyle, Vec<Diagnostic>) {
    check_with_cache(style, lint, None)
}

pub(super) fn check_with_editor(style: &J) -> (CompiledStyle, Option<super::LayerEditor>, Vec<Diagnostic>) {
    check_inner(style, false, None, true)
}

pub(super) fn check_with_cache<'a>(
    style: &'a J,
    lint: bool,
    reuse: Option<super::incremental::Reuse<'a>>,
) -> (CompiledStyle, Vec<Diagnostic>) {
    let (compiled, _, diagnostics) = check_inner(style, lint, reuse, false);
    (compiled, diagnostics)
}

fn check_inner<'a>(
    style: &'a J,
    lint: bool,
    reuse: Option<super::incremental::Reuse<'a>>,
    build_editor: bool,
) -> (CompiledStyle, Option<super::LayerEditor>, Vec<Diagnostic>) {
    let mut out = Report { diagnostics: Vec::new(), lint };
    let compiler = LayerCompiler::new(style);
    let mut unused = check_sources(style, lint, &mut out);
    let sections = super::root::sections(style, &compiler.global_state().0, &mut |code, path, message| {
        out.error(code, path, message)
    });
    // Diagnostics use JSON indices. Sharing indices count only compiled layers.
    let mut source_indices = Vec::with_capacity(style["layers"].as_array().map_or(0, Vec::len));
    let (layers, issues) = compiler.compile_cached(reuse, |source| source_indices.push(source));
    let geojson = super::geojson_options(style, |id, source| out.geojson_options(id, source));
    let compiled = CompiledStyle { geojson, sections, layers, global_state: compiler.global_state().clone() };
    if lint && let Some(terrain) = style["terrain"].as_object() {
        if let Some(id) = terrain.get("source").and_then(J::as_str) {
            unused.remove(id);
            if style["sources"].get(id).is_none() {
                out.warn(UnknownSource, "terrain.source", format!("Unknown source {id:?}."));
            } else if style["sources"][id]["type"].as_str().is_some_and(|t| known_source(t) && t != "raster-dem") {
                out.warn(SourceType, "terrain.source", "Expected a raster-dem source.");
            }
        } else if !terrain.contains_key("source") {
            out.warn(Structure, "terrain.source", "Missing terrain source.");
        }
    }
    let Some(layers) = style["layers"].as_array() else {
        if style.is_object() {
            out.error(Structure, "layers", "Expected an array of layers.");
        }
        return (compiled, None, out.diagnostics);
    };
    let mut ids = BTreeSet::new();
    let mut programs = source_indices.into_iter().zip(compiled.layers.iter()).peekable();
    for (i, layer) in layers.iter().enumerate() {
        let path = LayerPath(i);
        match layer["id"].as_str() {
            None => out.error(Structure, format!("{path}.id"), "Expected a layer ID."),
            Some(id) if !ids.insert(id) => {
                out.error(DuplicateLayer, format!("{path}.id"), format!("Duplicate layer ID {id:?}."))
            }
            _ => {}
        }
        let parent = compiler.parents.parent(layer);
        if layer.get("ref").is_some() {
            for field in super::compatibility::PROHIBITED_ON_REF {
                if layer.get(field).is_some() {
                    out.error(
                        InvalidReference,
                        format!("{path}.{field}"),
                        format!("A ref layer inherits {field} from its parent."),
                    );
                }
            }
        }
        out.legacy_filter(path, layer);
        if layer.get("ref").is_some() && parent.is_none_or(|p| p.get("ref").is_some() || !p["type"].is_string()) {
            out.error(
                InvalidReference,
                format!("{path}.ref"),
                "Expected a direct reference to an existing non-ref layer.",
            );
        }
        if let Some((_, program)) = programs.next_if(|(source, _)| *source == i) {
            check_layer(&mut out, i, layer, parent, program, |id| {
                unused.remove(id);
                &style["sources"][id]
            });
        }
    }
    out.diagnostics.extend(issues);
    for id in unused {
        out.warn(UnusedSource, format!("sources[{id:?}]"), "No layer or terrain uses this source.");
    }
    let editor = if build_editor && !out.diagnostics.iter().any(|d| d.severity == Severity::Error) {
        super::LayerEditor::from_compiled(style, compiler, compiled.layers.clone())
    } else {
        None
    };
    (compiled, editor, out.diagnostics)
}

// Full documents and inserted layers share source compatibility, zoom, property and filter checks.
fn check_layer<'a>(
    out: &mut Report,
    i: usize,
    layer: &J,
    parent: Option<&J>,
    program: &Layer,
    mut lookup: impl FnMut(&str) -> &'a J,
) {
    let lint = out.lint;
    let path = LayerPath(i);
    let get = |key| inherited(layer, parent, key).unwrap_or(&J::Null);
    let ty = program.data.ty.name();
    if matches!(program.data.ty, LayerType::Unsupported(_)) {
        out.error(Structure, format!("{path}.type"), format!("Unknown layer type {ty:?}."));
    }
    for key in ["minzoom", "maxzoom"] {
        if let Some(z) = layer.get(key)
            && let Err(issue) = check_layer_zoom(i, key, z.as_f64())
        {
            out.diagnostics.push(issue);
        }
    }
    if lint && program.data.min_zoom >= program.data.max_zoom {
        out.warn(ZoomRange, format!("{path}.maxzoom"), "This layer is hidden at every zoom.");
    }
    let source = if ty == "background" {
        // Background layers ignore source references but still require string fields.
        for field in ["source", "source-layer"] {
            if layer.get(field).is_some_and(|value| !value.is_string()) {
                out.error(SourceType, format!("{path}.{field}"), "Expected a string.");
            }
        }
        &J::Null
    } else if let Some(id) = get("source").as_str() {
        let source = lookup(id);
        if source.is_null() {
            out.error(UnknownSource, format!("{path}.source"), format!("Source {id:?} is not declared."));
        } else if let Some(kind) = source["type"].as_str().filter(|t| known_source(t)) {
            // GL JS checks source requirements only on non-ref layers.
            if ty == "line"
                && parent.is_none()
                && crate::value::json_truthy(&layer["paint"]["line-gradient"])
                && (kind != "geojson" || source["lineMetrics"] != true)
            {
                out.error(
                    SourceType,
                    format!(r#"{path}.paint["line-gradient"]"#),
                    "line-gradient requires a GeoJSON source with lineMetrics enabled.",
                );
            }
            let allowed = match ty {
                "raster" => matches!(kind, "raster" | "video" | "image"),
                "hillshade" | "color-relief" => kind == "raster-dem",
                _ => matches!(kind, "vector" | "geojson"),
            };
            if ty == "raster" && kind == "geojson" {
                if lint {
                    out.warn(SourceType, format!("{path}.source"), "A GeoJSON source provides no raster tiles.");
                }
            } else if !allowed {
                out.error(SourceType, format!("{path}.source"), format!("{ty} cannot use a {kind} source."));
            }
            if kind == "vector" && !get("source-layer").is_string() {
                out.error(Structure, format!("{path}.source-layer"), "Vector layers require a source-layer name.");
            } else if kind != "vector" && layer.get("source-layer").is_some_and(|v| !v.is_string()) {
                out.error(SourceType, format!("{path}.source-layer"), "Expected a string.");
            } else if lint && kind != "vector" && get("source-layer").is_string() {
                out.warn(SourceType, format!("{path}.source-layer"), "Only vector sources have named source layers.");
            }
        }
        source
    } else {
        out.error(Structure, format!("{path}.source"), "Expected a source name.");
        &J::Null
    };
    let context = DeclarationContext { path, ty, source, layout: get("layout"), paint: &layer["paint"] };
    out.raster_resampling(&context);
    out.properties("layout", layer, &context, program, None);
    out.properties("paint", layer, &context, program, None);
    out.filter_state(path, layer, program);
    if lint {
        check_filter(out, program, path);
    }
}

pub(super) fn check_insert(
    i: usize,
    raw: &J,
    program: &Layer,
    sources: &crate::hash::HashMap<String, J>,
    errors: &mut Vec<Diagnostic>,
) {
    let mut report = Report { diagnostics: Vec::new(), lint: false };
    report.legacy_filter(LayerPath(i), raw);
    check_layer(&mut report, i, raw, None, program, |id| sources.get(id).unwrap_or(&J::Null));
    errors.extend(report.diagnostics.into_iter().filter(|d| d.severity == Severity::Error));
}

fn check_sources<'a>(style: &'a J, lint: bool, out: &mut Report) -> BTreeSet<&'a str> {
    let mut unused = BTreeSet::new();
    if !style.is_object() {
        out.error(Structure, "$", "Expected a style object.");
        return unused;
    }
    if style["version"].as_f64() != Some(8.) {
        out.error(Version, "version", "Expected style version 8.");
    }
    document::root(out, style);
    if let Some(sources) = style["sources"].as_object() {
        for (id, source) in sources {
            out.source(id, source);
            if lint {
                unused.insert(id.as_str());
            }
        }
    } else {
        out.error(Structure, "sources", "Expected a source object.");
    }
    unused
}

fn check_filter(out: &mut Report, layer: &Layer, path: LayerPath) {
    let Some(filter) = &layer.data.filter else { return };
    if matches!(filter.expr.node, Node::Literal(Value::Bool(true))) {
        out.warn(RedundantFilter, format!("{path}.filter"), "This filter always passes.");
    } else if layer.data.min_zoom < layer.data.max_zoom
        // An overzoomed layer may filter at a lower tile zoom.
        && filter.filter_constraints(f64::NEG_INFINITY..f64::INFINITY).is_impossible()
    {
        out.warn(ImpossibleFilter, format!("{path}.filter"), "No feature can pass this filter at any zoom.");
    }
}
