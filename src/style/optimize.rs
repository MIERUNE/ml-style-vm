use super::{
    LayerRefs, LayerType, Paint, inherited,
    programs::{Syntax, builtin_spec},
};
use crate::{Node, Spec, Value, hash::HashMap};
use alloc::vec::Vec;
use serde_json::Value as J;

/// Simplify constant numeric and boolean paint expressions and scalar-output paint matches.
///
/// Returns the number of changed expressions. A folded constant stays a `literal` expression.
/// Adjacent `match` arms with the same scalar output can share a list of labels.
/// Explicit property declarations are preserved, including values equal to their defaults.
/// Layout and filters are kept as written because their JSON is used to group layers.
pub fn optimize(style: &mut J) -> usize {
    optimize_with_options(style, &OptimizationOptions::default()).changed
}

/// Paint rewrites to apply with [`optimize_with_options`].
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
#[must_use]
pub struct OptimizationOptions {
    /// Fold constant numeric and boolean paint expressions. Enabled by default.
    pub fold_constants: bool,
    /// Combine adjacent match arms with equal scalar outputs. Enabled by default.
    pub merge_matches: bool,
    /// Fold a numeric or boolean case selected by literal conditions, even
    /// when a branch that cannot run reads the feature.
    pub simplify_cases: bool,
    /// Also combine nonadjacent arms with identical scalar outputs.
    pub reorder_labels: bool,
    /// Specialize paint for features passing the current filter. Keep that filter
    /// in place or optimize again from the original style after changing it.
    pub prune_by_filter: bool,
}

impl OptimizationOptions {
    /// Fold constant numeric and boolean paint expressions. Enabled by default.
    pub fn with_fold_constants(mut self, enabled: bool) -> Self {
        self.fold_constants = enabled;
        self
    }

    /// Combine adjacent match arms with equal scalar outputs. Enabled by default.
    pub fn with_merge_matches(mut self, enabled: bool) -> Self {
        self.merge_matches = enabled;
        self
    }

    /// Fold cases whose selected branch can be determined at compile time.
    pub fn with_simplify_cases(mut self, enabled: bool) -> Self {
        self.simplify_cases = enabled;
        self
    }

    /// Allow nonadjacent match arms with equal outputs to be combined.
    pub fn with_reorder_labels(mut self, enabled: bool) -> Self {
        self.reorder_labels = enabled;
        self
    }

    /// Specialize paint for the current filter. Reoptimize the original style if the filter changes.
    pub fn with_prune_by_filter(mut self, enabled: bool) -> Self {
        self.prune_by_filter = enabled;
        self
    }
}

impl Default for OptimizationOptions {
    fn default() -> Self {
        Self {
            fold_constants: true,
            merge_matches: true,
            simplify_cases: false,
            reorder_labels: false,
            prune_by_filter: false,
        }
    }
}

/// Counts of changes applied during style optimization.
#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct OptimizationReport {
    /// Paint declarations changed.
    pub changed: usize,
    /// Constants folded during optimization.
    pub constants_folded: usize,
    /// Match expressions compacted during optimization.
    pub matches_compacted: usize,
    /// Number of match nodes specialized, including nested matches.
    pub matches_pruned: usize,
}

/// Apply the selected paint rewrites and count modified declarations.
pub fn optimize_with_options(style: &mut J, options: &OptimizationOptions) -> OptimizationReport {
    let mut report = OptimizationReport::default();
    // Legacy ref layers inherit their type, but always provide their own paint.
    let Some(layers) = style.get("layers").and_then(J::as_array) else { return report };
    let refs = LayerRefs::new(layers);
    // Cache the decision as well as the replacement. Large expressions that
    // cannot be folded often recur verbatim across many layers. Borrow their
    // syntax until all decisions are made, then apply the edits in place.
    let mut decisions = HashMap::default();
    let mut edits = Vec::new();
    for (i, layer) in layers.iter().enumerate() {
        let Some(paint) = layer.get("paint").and_then(J::as_object) else { continue };
        let Some(ty) = inherited(layer, refs.parent(layer), "type").and_then(J::as_str) else { continue };
        let layer_type = LayerType::parse(ty);
        let Some(index) = layer_type.index() else { continue };
        // Filter zoom can differ from paint zoom. Only use facts valid across all zooms.
        let constraints = if options.prune_by_filter {
            inherited(layer, refs.parent(layer), "filter")
                .and_then(|f| crate::compile_filter(f, None).ok())
                // The layer compiler drops unsupported filters. Binding document
                // state can also change whether a filter compiles.
                .filter(|f| super::compiler::accepts_filter(&layer_type, f))
                .filter(|f| !f.dependencies().intersects(crate::Dependencies::GLOBAL_STATE))
                .map(|f| f.filter_constraints(f64::NEG_INFINITY..f64::INFINITY))
                .filter(|c| !c.is_impossible())
        } else {
            None
        };
        for (name, input) in paint {
            if !input.is_array() || crate::check_expression_depth(input).is_err() {
                continue;
            }
            let Some(spec) = builtin_spec::<Paint>(index, name) else { continue };
            // A pruned expression belongs to this layer. Fold newly constant
            // parents and merge adjacent arms exposed by removing a label.
            if let Some(c) = &constraints
                && let Some((mut value, count)) = specialize(input, spec, c)
            {
                let fold = options.fold_constants && matches!(spec.ty, "number" | "boolean");
                let rewritten = (value[0] != "literal").then(|| optimize_paint(&value, spec, fold, options)).flatten();
                if !super::validation::paint_literal_in_range(ty, name, rewritten.as_ref().unwrap_or(&value)) {
                    continue;
                }
                report.matches_pruned += count;
                if let Some(rewritten) = rewritten {
                    report.record_rewrite(&rewritten);
                    value = rewritten;
                }
                edits.push((i, name.clone(), value));
                continue;
            }
            let fold_constant = options.fold_constants
                && matches!(spec.ty, "number" | "boolean")
                && crate::is_expression(input)
                && input[0] != "literal";
            let simplify_case = options.simplify_cases && matches!(spec.ty, "number" | "boolean") && input[0] == "case";
            if !fold_constant && !simplify_case && (!options.merge_matches || input[0] != "match") {
                continue;
            }
            let replacement = decisions.entry((index, name.as_str(), Syntax(input))).or_insert_with(|| {
                optimize_paint(input, spec, fold_constant, options)
                    .filter(|value| super::validation::paint_literal_in_range(ty, name, value))
            });
            if let Some(value) = replacement {
                report.record_rewrite(value);
                edits.push((i, name.clone(), value.clone()));
            }
        }
    }
    drop(refs);
    drop(decisions);
    report.changed = edits.len();
    let layers = style["layers"].as_array_mut().unwrap();
    for (i, name, value) in edits {
        layers[i]["paint"][name] = value;
    }
    report
}

impl OptimizationReport {
    fn record_rewrite(&mut self, value: &J) {
        if value[0] == "literal" {
            self.constants_folded += 1;
        } else {
            self.matches_compacted += 1;
        }
    }
}

fn specialize(input: &J, spec: &Spec<'_>, constraints: &crate::FilterConstraints) -> Option<(J, usize)> {
    if !crate::is_expression(input) || input[0] == "literal" {
        return None;
    }
    if !contains_match(input) {
        return None;
    }
    // Reject invalid input, including duplicate labels and unreachable output errors.
    crate::compile_with_spec(input, spec, None, true).ok()?;
    let (value, count) = prune_validated(input, constraints)?;
    crate::compile_with_spec(&value, spec, None, true).ok()?;
    Some((value, count))
}

/// The caller has already compiled this declaration, including its depth check.
pub(super) fn prune_validated(input: &J, constraints: &crate::FilterConstraints) -> Option<(J, usize)> {
    let mut value = input.clone();
    let count = prune_matches(&mut value, constraints);
    if count == 0 {
        return None;
    }
    if !value.is_array() {
        value = serde_json::json!(["literal", value]);
    }
    Some((value, count))
}

pub(super) fn contains_match(value: &J) -> bool {
    match value.as_array().and_then(|args| args.split_first()) {
        Some((op, _)) if op == "match" => true,
        Some((op, args)) if op != "literal" => args.iter().any(contains_match),
        _ => false,
    }
}

fn prune_matches(value: &mut J, constraints: &crate::FilterConstraints) -> usize {
    let Some(args) = value.as_array_mut() else { return 0 };
    let Some(op) = args.first().and_then(J::as_str) else { return 0 };
    if matches!(op, "literal" | "within" | "distance") {
        return 0;
    }
    let is_match = op == "match";
    let last = args.len() - 1;
    let mut count = 0;
    for (i, child) in args.iter_mut().enumerate().skip(1) {
        // Label arrays are data, even when their first string names an operator.
        if is_match && i < last && i % 2 == 0 {
            continue;
        }
        count += prune_matches(child, constraints);
    }
    if is_match && let Some(replacement) = prune_match(args, constraints) {
        *value = replacement;
        count += 1;
    }
    count
}

fn prune_match(args: &[J], constraints: &crate::FilterConstraints) -> Option<J> {
    let [op, input, rest @ .., fallback] = args else { return None };
    let [get, J::String(key)] = input.as_array()?.as_slice() else { return None };
    if get != "get" || !matches!(fallback, J::Number(_) | J::Bool(_) | J::String(_)) {
        return None;
    }
    let (arms, tail) = rest.as_chunks::<2>();
    if !tail.is_empty() || arms.iter().any(|[_, out]| core::mem::discriminant(out) != core::mem::discriminant(fallback))
    {
        return None;
    }
    let mut kept = vec![op.clone(), input.clone()];
    let mut changed = false;
    let mut covered = 0;
    for [label, output] in arms {
        let allowed = |l: &J| constraints.property_allows(key, Some(&Value::from_json(l)));
        let mut label = label.clone();
        if let J::Array(group) = &mut label {
            let original = group.len();
            group.retain(allowed);
            changed |= group.len() != original;
            if group.is_empty() {
                continue;
            }
            covered += group.len();
        } else if allowed(&label) {
            covered += 1;
        } else {
            changed = true;
            continue;
        }
        kept.extend([label, output.clone()]);
    }
    if kept.len() == 2 {
        return Some(fallback.clone());
    }
    // Compiled labels are unique. One arm covering the entire finite domain always wins.
    if kept.len() == 4 && constraints.property_values(key).is_some_and(|values| values.len() == covered) {
        return kept.pop();
    }
    kept.push(fallback.clone());
    changed.then_some(J::Array(kept))
}

fn optimize_paint(input: &J, spec: &Spec<'_>, fold_constant: bool, options: &OptimizationOptions) -> Option<J> {
    let compact_match = options.merge_matches.then(|| compact_paint_match(input, options.reorder_labels)).flatten();
    let simplify_case = options.simplify_cases && matches!(spec.ty, "number" | "boolean") && input[0] == "case";
    if !fold_constant && !simplify_case && compact_match.is_none() {
        return None;
    }
    let expr = crate::compile_with_spec(input, spec, None, true).ok()?;
    let mut node = &expr.expr.node;
    if simplify_case {
        while let Node::Case { branches, otherwise } = node {
            let mut selected = &otherwise.node;
            for (test, result) in branches {
                match test.node {
                    Node::Literal(Value::Bool(false)) => continue,
                    Node::Literal(Value::Bool(true)) => {
                        selected = &result.node;
                        break;
                    }
                    _ => return None,
                }
            }
            node = selected;
        }
    }
    match node {
        Node::Literal(Value::Number(value)) if (fold_constant || simplify_case) && value.is_finite() => {
            Some(serde_json::json!(["literal", value]))
        }
        Node::Literal(Value::Bool(value)) if fold_constant || simplify_case => {
            Some(serde_json::json!(["literal", value]))
        }
        _ => compact_match,
    }
}

fn compact_paint_match(input: &J, reorder: bool) -> Option<J> {
    let args = input.as_array()?;
    if args.len() < 7 || args.len() % 2 == 0 || args[0] != "match" {
        return None;
    }
    let (fallback, prefix) = args.split_last()?;
    let (arms, _) = prefix[2..].as_chunks::<2>();
    // If an output could evaluate code, merging arms could shift a runtime error's
    // argument index. Restrict all outputs, including the fallback, to scalar literals.
    let scalar = |v: &J| matches!(v, J::Bool(_) | J::Number(_) | J::String(_));
    if !scalar(fallback)
        || !arms.iter().all(|[_, value]| scalar(value))
        || !reorder && !arms.windows(2).any(|p| Syntax(&p[0][1]) == Syntax(&p[1][1]))
    {
        return None;
    }
    let mut optimized = prefix[..2].to_vec();
    if reorder {
        let mut groups = crate::hash::IndexMap::<Syntax, Vec<&J>>::default();
        for [label, value] in arms {
            groups.entry(Syntax(value)).or_default().push(label);
        }
        if groups.len() == arms.len() {
            return None;
        }
        for (Syntax(value), labels) in groups {
            let label = if let [one] = labels.as_slice() {
                (*one).clone()
            } else {
                J::Array(
                    labels
                        .into_iter()
                        .flat_map(|l| l.as_array().map(Vec::as_slice).unwrap_or(core::slice::from_ref(l)))
                        .cloned()
                        .collect(),
                )
            };
            optimized.extend([label, value.clone()]);
        }
        optimized.push(fallback.clone());
        return Some(J::Array(optimized));
    }
    let mut arms = arms.iter().peekable();
    while let Some([label, value]) = arms.next() {
        if arms.peek().is_some_and(|arm| Syntax(&arm[1]) == Syntax(value)) {
            let mut labels = Vec::new();
            let mut append = |label: &J| match label {
                J::Array(group) => labels.extend(group.iter().cloned()),
                label => labels.push(label.clone()),
            };
            append(label);
            while let Some([label, _]) = arms.next_if(|arm| Syntax(&arm[1]) == Syntax(value)) {
                append(label);
            }
            optimized.push(J::Array(labels));
        } else {
            optimized.push(label.clone());
        }
        optimized.push(value.clone());
    }
    optimized.push(fallback.clone());
    Some(J::Array(optimized))
}
