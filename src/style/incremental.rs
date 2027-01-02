//! Share immutable programs between revisions. Rebuild order-dependent indices
//! and validate references against the current document.
use super::{
    Diagnostic, Style,
    programs::{Declaration, Syntax},
};
use crate::{Expression, ParseError, hash::HashMap};
use alloc::sync::Arc;
use alloc::vec::Vec;
use serde_json::Value as J;

/// A compiled style and all findings for this revision, including warnings.
#[derive(Debug)]
#[must_use]
pub struct Compilation {
    style: Style,
    diagnostics: Vec<Diagnostic>,
}

impl Compilation {
    pub(super) fn new(input: &J, compiled: super::CompiledStyle, diagnostics: Vec<Diagnostic>) -> Self {
        Self {
            style: Style::assemble(input, input.get("sources").cloned(), input.get("metadata").cloned(), compiled),
            diagnostics,
        }
    }

    /// The usable style, with fallbacks for invalid inputs.
    pub fn style(&self) -> &Style {
        &self.style
    }

    /// All warnings and errors, in document order.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        &self.diagnostics
    }

    /// Take ownership of both the fallback style and its findings.
    pub fn into_parts(self) -> (Style, Vec<Diagnostic>) {
        (self.style, self.diagnostics)
    }

    /// Accept warnings. On error return all findings, including warnings.
    pub fn into_result(self) -> Result<Style, crate::Errors<Diagnostic>> {
        if self.diagnostics.iter().any(|d| d.severity == super::Severity::Error) {
            Err(self.diagnostics.into())
        } else {
            Ok(self.style)
        }
    }
}

struct CachedLayer {
    definition: J,
    parent: Option<J>,
    data: Arc<super::LayerData>,
    keys: Vec<Arc<[u8]>>,
}

/// Compile successive JSON revisions. Retain this compiler to reuse unchanged layers
/// and expressions. Each returned style remains usable after subsequent edits.
#[derive(Default)]
pub struct StyleCompiler {
    programs: HashMap<Arc<[u8]>, Arc<Expression>>,
    layers: HashMap<alloc::string::String, Arc<CachedLayer>>,
    state: J,
    reused: usize,
}

impl StyleCompiler {
    /// Start with an empty cache.
    pub fn new() -> Self {
        Self::default()
    }

    /// Compile and validate a borrowed revision. The caller owns the editable JSON.
    pub fn compile(&mut self, style: &J) -> Compilation {
        let mut next = Self { state: style["state"].clone(), ..Default::default() };
        let same_state = Syntax(&self.state) == Syntax(&next.state);
        let reuse = Reuse { previous: self, next: &mut next, same_state, keys: Vec::new() };
        let (compiled, diagnostics) = super::validation::check_with_cache(style, false, Some(reuse));
        let result = Compilation::new(style, compiled, diagnostics);
        if style["layers"].is_array() {
            *self = next;
        } else {
            self.reused = 0;
        }
        result
    }

    /// Distinct filter and property expressions reused from the preceding revision.
    pub fn reused_expressions(&self) -> usize {
        self.reused
    }

    /// Distinct expression programs retained for the next revision.
    pub fn cached_expressions(&self) -> usize {
        self.programs.len()
    }
}

pub(super) struct Reuse<'a> {
    previous: &'a StyleCompiler,
    next: &'a mut StyleCompiler,
    same_state: bool,
    pub(super) keys: Vec<Arc<[u8]>>,
}

impl<'a> Reuse<'a> {
    // The editor supplies an empty previous cache when it replaces defaults.
    pub(super) fn fixed_state(previous: &'a StyleCompiler, next: &'a mut StyleCompiler) -> Self {
        Self { previous, next, same_state: true, keys: Vec::new() }
    }
}

fn unchanged(expr: &Expression, old: &J, new: &J) -> bool {
    expr.all_global_state_keys(|key| Syntax(&old[key]["default"]) == Syntax(&new[key]["default"]))
}

impl Reuse<'_> {
    fn retain(&mut self, id: &str, entry: Arc<CachedLayer>) {
        for key in &entry.keys {
            if let Some(expr) = self.previous.programs.get(key)
                && self.next.programs.insert(key.clone(), expr.clone()).is_none()
            {
                self.next.reused += 1;
            }
        }
        self.next.layers.insert(id.into(), entry);
    }

    pub(super) fn layer(&mut self, definition: &J, parent: Option<&J>) -> Option<Arc<super::LayerData>> {
        self.keys.clear();
        let id = definition["id"].as_str()?;
        let entry = self.previous.layers.get(id)?;
        if Syntax(&entry.definition) != Syntax(definition) || entry.parent.as_ref().map(Syntax) != parent.map(Syntax) {
            return None;
        }
        if !self.same_state
            && !entry.keys.iter().all(|key| {
                self.previous
                    .programs
                    .get(key)
                    .is_some_and(|expr| unchanged(expr, &self.previous.state, &self.next.state))
            })
        {
            return None;
        }
        self.retain(id, entry.clone());
        Some(entry.data.clone())
    }

    /// `bounded` is whether the caller has checked the depth of both definitions.
    pub(super) fn remember(&mut self, definition: &J, parent: Option<&J>, layer: &super::Layer, bounded: bool) {
        let Some(id) = definition["id"].as_str() else { return };
        if layer.has_uncompiled_inputs() {
            if self.same_state
                && let Some(entry) = self.previous.layers.get(id)
            {
                self.retain(id, entry.clone());
            }
            return;
        }
        // Only clone bounded trees. An invalid, deeply nested extension can
        // otherwise overflow the stack even when no expression reads it.
        if !bounded && !(crate::fits_depth(definition, 0) && parent.is_none_or(|p| crate::fits_depth(p, 0))) {
            return;
        }
        self.next.layers.insert(
            id.into(),
            Arc::new(CachedLayer {
                definition: definition.clone(),
                parent: parent.cloned(),
                data: layer.data.clone(),
                keys: core::mem::take(&mut self.keys),
            }),
        );
    }

    pub(super) fn resolve(
        &mut self,
        declaration: Declaration<'_>,
        input: &J,
        build: impl FnOnce() -> Result<Expression, Vec<ParseError>>,
    ) -> Result<super::programs::ProgramEntry, Vec<ParseError>> {
        // Keep exact syntax, including object order and signed zero, without
        // retaining a second JSON tree. Only distinct programs reach this path.
        let mut key = match declaration {
            Declaration::Filter => vec![0],
            Declaration::Builtin(id) => vec![1, id],
            Declaration::Custom(_) => return build().map(|e| (Arc::new(e), None)),
        };
        crate::value::append_json(&mut key, input);
        if let Some((key, expr)) = self.next.programs.get_key_value(key.as_slice()) {
            return Ok((expr.clone(), Some(key.clone())));
        }
        let program = match self.previous.programs.get(key.as_slice()) {
            Some(expr) if self.same_state || unchanged(expr, &self.previous.state, &self.next.state) => {
                self.next.reused += 1;
                expr.clone()
            }
            _ => Arc::new(build()?),
        };
        let key: Arc<[u8]> = key.into();
        self.next.programs.insert(key.clone(), program.clone());
        Ok((program, Some(key)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reordered_layers_share_data_but_recompute_groups_and_validate_sources() {
        let mut input = json!({"version":8,"sources":{"s":{"type":"geojson","data":"points.json"}},"layers":[
            {"id":"base","type":"line","source":"s","filter":["has","kind"]},
            {"id":"ref","ref":"base"},
            {"id":"background","type":"background"}
        ]});
        let mut compiler = StyleCompiler::new();
        let old = compiler.compile(&input).into_result().unwrap();
        input["layers"].as_array_mut().unwrap().rotate_right(1);
        let new = compiler.compile(&input).into_result().unwrap();
        for (i, j) in [(0, 1), (1, 2), (2, 0)] {
            assert!(Arc::ptr_eq(&old.layers()[i].data, &new.layers()[j].data));
        }
        assert_eq!(old.layers()[1].layout_group_index(), 0);
        assert_eq!(new.layers()[2].layout_group_index(), 1);
        input["layers"][1]["filter"] = json!(["has", "changed"]);
        let changed = compiler.compile(&input).into_result().unwrap();
        assert!(!Arc::ptr_eq(&changed.layers()[2].data, &new.layers()[2].data));
        assert!(Arc::ptr_eq(&changed.layers()[0].data, &new.layers()[0].data));
        input["sources"] = json!({});
        let invalid = compiler.compile(&input);
        assert_eq!(invalid.diagnostics(), super::super::validate(&input));
        assert!(invalid.into_result().is_err());
    }

    #[test]
    fn changing_one_default_keeps_unrelated_layers() {
        let mut style = json!({"version":8,"sources":{},"state":{"a":{"default":0.2},"b":{"default":0.4}},"layers":[
            {"id":"a","type":"background","paint":{"background-opacity":["number",["global-state","a"]]}},
            {"id":"b","type":"background","paint":{"background-opacity":["number",["global-state","b"]]}},
            {"id":"c","type":"background"}
        ]});
        let mut compiler = StyleCompiler::new();
        let first = compiler.compile(&style).into_result().unwrap();
        style["state"]["a"]["default"] = json!(0.7);
        let second = compiler.compile(&style).into_result().unwrap();
        for i in 0..3 {
            assert_eq!(Arc::ptr_eq(&first.layers()[i].data, &second.layers()[i].data), i != 0);
        }
        for (revision, expected) in [(&first, 0.2), (&second, 0.7)] {
            let opacity = revision.layers()[0].paint(super::super::Paint::BackgroundOpacity);
            assert_eq!(opacity.evaluate(&crate::EvalContext::at_zoom(0.)).as_f64(), Some(expected));
        }
    }

    #[test]
    fn duplicate_ids_keep_distinct_fallbacks_and_report_current_positions() {
        let mut style = json!({"version":8,"sources":{},"layers":[
            {"id":"bg","type":"background","paint":{"background-opacity":0.2}},
            {"id":"bg","type":"background","paint":{"background-opacity":0.8}}
        ]});
        let mut compiler = StyleCompiler::new();
        for _ in 0..3 {
            let result = compiler.compile(&style);
            assert_eq!(result.diagnostics(), super::super::validate(&style));
            for (i, layer) in result.style().layers().iter().enumerate() {
                let opacity = layer.paint(super::super::Paint::BackgroundOpacity);
                assert_eq!(
                    opacity.evaluate(&crate::EvalContext::at_zoom(0.)).as_f64(),
                    style["layers"][i]["paint"]["background-opacity"].as_f64()
                );
            }
            assert!(result.into_result().is_err());
            style["layers"].as_array_mut().unwrap().reverse();
        }
    }

    #[test]
    fn invalid_edits_do_not_displace_valid_programs() {
        let mut compiler = StyleCompiler::new();
        let mut input = json!({"version":8,"sources":{},"layers":[{"id":"bg","type":"background","paint":{"background-opacity":["step",["zoom"],0,5,1]}}]});
        let old = compiler.compile(&input).into_result().unwrap();
        let mut invalid = input.clone();
        invalid["layers"][0]["paint"]["background-opacity"] = json!(["+", 1, "oops"]);
        assert!(compiler.compile(&invalid).into_result().is_err());
        invalid["layers"] = json!(false);
        assert!(compiler.compile(&invalid).into_result().is_err());
        let restored = compiler.compile(&input).into_result().unwrap();
        assert!(Arc::ptr_eq(&old.layers()[0].data, &restored.layers()[0].data));
        input["layers"] = json!([]);
        compiler.compile(&input).into_result().unwrap();
        assert!(compiler.layers.is_empty());
        assert_eq!(compiler.cached_expressions(), 0);
    }
}
