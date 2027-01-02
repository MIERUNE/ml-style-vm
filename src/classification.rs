//! Retain a branch index across changes to a categorical, stepped, or conditional palette.
use crate::{
    Dependencies, EvalContext, Expression, Feature, GlobalState, PropertyRef, PropertyValue, Value,
    color::Color,
    compound::Evaluator,
    expr::{BindingScope, Cases, Expr, FormatSection, Node, TreeContext},
    property::PropertyRepr,
};
use alloc::{sync::Arc, vec::Vec};

#[inline]
fn is_feature_only(deps: Dependencies) -> bool {
    let allowed = Dependencies::FEATURE_PROPERTIES | Dependencies::FEATURE_ID | Dependencies::GEOMETRY_TYPE;
    allowed.contains(deps)
}

#[inline]
fn is_classifiable_root(deps: Dependencies) -> bool {
    let allowed = Dependencies::FEATURE_PROPERTIES
        | Dependencies::FEATURE_ID
        | Dependencies::GEOMETRY_TYPE
        | Dependencies::GLOBAL_STATE;
    !deps.without_global_state().is_empty() && allowed.contains(deps)
}

/// Collect all dependencies reachable from `root`, following `var` bindings in O(N) over `let` DAGs.
fn expr_deps(root: &Expr) -> Dependencies {
    fn visit(e: &Expr, seen: &mut Vec<*const Expr>, out: &mut Dependencies) {
        *out = *out | Dependencies::direct(e);
        if let Node::Var { bound, .. } = &e.node {
            let ptr = Arc::as_ptr(bound);
            if !seen.contains(&ptr) {
                seen.push(ptr);
                visit(bound, seen, out);
            }
            return;
        }
        e.each_child(|child| visit(child, seen, out));
    }
    let mut seen = Vec::new();
    let mut out = Dependencies::default();
    visit(root, &mut seen, &mut out);
    out
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Input {
    Id,
    Property(Arc<str>),
}

impl Input {
    fn parse(expr: &Expr) -> Option<Self> {
        match &expr.node {
            Node::Compound { name: "id", .. } => Some(Self::Id),
            Node::Compound { evaluator: Evaluator::GetProperty(key), .. } => Some(Self::Property(key.clone())),
            _ => None,
        }
    }

    pub(crate) fn numeric(expr: &Expr) -> Option<Self> {
        // An untyped input gets a number assertion. An explicit assertion
        // with a fallback has different semantics.
        match &expr.node {
            Node::Assertion { args, .. } if args.len() == 1 && expr.ty == crate::Type::Number => Self::parse(&args[0]),
            _ => Self::parse(expr),
        }
    }

    pub(crate) fn read<'a>(&self, feature: &'a Feature) -> PropertyRef<'a> {
        match self {
            Self::Id => feature.id.as_ref().map(PropertyRef::from),
            Self::Property(key) => feature.properties.get(key),
        }
        .unwrap_or(PropertyRef::Null)
    }
}

#[derive(Clone, Debug)]
enum PlanNode {
    Leaf(usize),
    Match {
        direct: Option<Input>,
        children_start: usize,
    },
    Step {
        direct: Option<Input>,
        children_start: usize,
    },
    Case {
        children_start: usize,
    },
    /// Single-stop `step` (`labels.len() == 1`) or `let` binding scope; advances to its child.
    Forward(usize),
}

#[derive(Clone, Debug)]
struct TreePlan {
    nodes: Vec<PlanNode>,
    children: Vec<usize>,
    root: usize,
    default_index: Option<usize>,
}

#[derive(Clone, Debug)]
enum Plan {
    FlatMatch(Input),
    FlatStep(Input),
    Tree(TreePlan),
}

/// A discrete color property split into a classifier and its palette.
///
/// Keep the indices returned by [Self::classify] for unchanged features while
/// [Self::same_classes] holds. The indices are local to this classification.
/// Equal colors in different branches retain distinct indices. The classifier
/// retains the compiled expression, sharing its label and threshold tables.
#[derive(Clone, Debug)]
pub struct ColorClassification {
    plan: Plan,
    expression: Arc<Expression>,
    colors: Vec<Color>,
}

struct TreeBuilder<'a> {
    expr: &'a Expression,
    tree: &'a TreeContext<'a>,
    colors: Vec<Color>,
    nodes: Vec<PlanNode>,
    children: Vec<usize>,
    needs_default: bool,
    has_branch: bool,
}

impl<'a> TreeBuilder<'a> {
    fn resolve_color(&self, output: &Expr) -> Option<Color> {
        resolve_leaf_color(self.expr, self.tree, output)
    }

    fn lower(&mut self, node: &Expr, allow_leaf: bool) -> Option<usize> {
        if allow_leaf && let Some(color) = self.resolve_color(node) {
            let color_idx = self.colors.len();
            self.colors.push(color);
            let idx = self.nodes.len();
            self.nodes.push(PlanNode::Leaf(color_idx));
            return Some(idx);
        }
        match &node.node {
            Node::Match { input, outputs, otherwise, .. } => {
                let direct = Input::parse(input);
                if direct.is_none() {
                    if !is_feature_only(expr_deps(input)) {
                        return None;
                    }
                    self.needs_default = true;
                }
                self.has_branch = true;
                let mut child_ids = Vec::with_capacity(outputs.len() + 1);
                for out in outputs {
                    child_ids.push(self.lower(out, true)?);
                }
                child_ids.push(self.lower(otherwise, true)?);
                let children_start = self.children.len();
                self.children.extend(child_ids);
                let idx = self.nodes.len();
                self.nodes.push(PlanNode::Match { direct, children_start });
                Some(idx)
            }
            Node::Step { input, labels, outputs, .. } => {
                if labels.len() == 1 {
                    let child = self.lower(&outputs[0], allow_leaf)?;
                    let idx = self.nodes.len();
                    self.nodes.push(PlanNode::Forward(child));
                    return Some(idx);
                }
                let direct = Input::numeric(input);
                if direct.is_none() && !is_feature_only(expr_deps(input)) {
                    return None;
                }
                self.needs_default = true;
                self.has_branch = true;
                let mut child_ids = Vec::with_capacity(outputs.len());
                for out in outputs {
                    child_ids.push(self.lower(out, true)?);
                }
                let children_start = self.children.len();
                self.children.extend(child_ids);
                let idx = self.nodes.len();
                self.nodes.push(PlanNode::Step { direct, children_start });
                Some(idx)
            }
            Node::Case { branches, otherwise } => {
                for (test, _) in branches {
                    if !is_feature_only(expr_deps(test)) {
                        return None;
                    }
                }
                self.needs_default = true;
                if !branches.is_empty() {
                    self.has_branch = true;
                }
                let mut child_ids = Vec::with_capacity(branches.len() + 1);
                for (_, out) in branches {
                    child_ids.push(self.lower(out, true)?);
                }
                child_ids.push(self.lower(otherwise, true)?);
                let children_start = self.children.len();
                self.children.extend(child_ids);
                let idx = self.nodes.len();
                self.nodes.push(PlanNode::Case { children_start });
                Some(idx)
            }
            Node::Let { bindings, result } => {
                if bindings.iter().any(|b| b.referenced) {
                    self.needs_default = true;
                }
                let _scope = BindingScope::enter(self.tree, bindings);
                let child = self.lower(result, allow_leaf)?;
                let idx = self.nodes.len();
                self.nodes.push(PlanNode::Forward(child));
                Some(idx)
            }
            _ => None,
        }
    }
}

fn resolve_leaf_color(expr: &Expression, tree: &TreeContext<'_>, output: &Expr) -> Option<Color> {
    if let Node::Literal(Value::Color(c)) = &output.node {
        return Some(**c);
    }
    if !expr_deps(output).without_global_state().is_empty() {
        return None;
    }
    expr.with_default(output.eval(tree)).as_color().copied()
}

fn try_flat(expr: &Arc<Expression>, tree: &TreeContext<'_>) -> Option<ColorClassification> {
    match &expr.expr.node {
        Node::Match { input, outputs, otherwise, .. } => {
            let input = Input::parse(input)?;
            let fallback = resolve_leaf_color(expr, tree, otherwise)?;
            let mut colors = Vec::with_capacity(outputs.len() + 1);
            for output in outputs {
                colors.push(resolve_leaf_color(expr, tree, output)?);
            }
            colors.push(fallback);
            Some(ColorClassification { plan: Plan::FlatMatch(input), expression: expr.clone(), colors })
        }
        Node::Step { input, labels, outputs, .. } if labels.len() > 1 => {
            let input = Input::numeric(input)?;
            let fallback = *expr.default.as_color()?;
            let mut colors = Vec::with_capacity(outputs.len() + 1);
            for output in outputs {
                colors.push(resolve_leaf_color(expr, tree, output)?);
            }
            colors.push(fallback);
            Some(ColorClassification { plan: Plan::FlatStep(input), expression: expr.clone(), colors })
        }
        _ => None,
    }
}

impl PropertyValue {
    /// Extract a palette using the declared defaults, without runtime overrides.
    /// See [Self::color_classification_with_state] for theme changes.
    pub fn color_classification(&self) -> Option<ColorClassification> {
        self.classification(&EvalContext::default())
    }

    /// Resolve discrete `match`, `step`, `case`, or nested combinations thereof
    /// over feature properties, feature ID, or geometry type. Each leaf color
    /// must be literal or depend only on global state. Resolve a fresh palette
    /// after a state change, and check [ColorClassification::same_classes]
    /// before reusing feature indices.
    ///
    /// Missing and null overrides use the declared defaults. As in ordinary
    /// evaluation, a bound state snapshot takes precedence over overrides.
    /// Returns `None` for unsupported expressions or non-color fallbacks.
    pub fn color_classification_with_state(&self, state: &GlobalState) -> Option<ColorClassification> {
        self.classification(&EvalContext::default().with_global_state(state.clone()))
    }

    fn classification(&self, ctx: &EvalContext<'_>) -> Option<ColorClassification> {
        let PropertyRepr::Expr(expr) = &self.0 else { return None };
        expr.with_bound_state(ctx, |ctx| {
            let tree = TreeContext::new(ctx);
            if let Some(flat) = try_flat(expr, &tree) {
                return Some(flat);
            }
            if !is_classifiable_root(expr_deps(&expr.expr)) {
                return None;
            }
            let mut builder = TreeBuilder {
                expr,
                tree: &tree,
                colors: Vec::new(),
                nodes: Vec::new(),
                children: Vec::new(),
                needs_default: false,
                has_branch: false,
            };
            let root = builder.lower(&expr.expr, false)?;
            if !builder.has_branch {
                return None;
            }
            let default_index = if builder.needs_default {
                let fallback = *expr.default.as_color()?;
                let idx = builder.colors.len();
                builder.colors.push(fallback);
                Some(idx)
            } else {
                None
            };
            let plan = Plan::Tree(TreePlan { nodes: builder.nodes, children: builder.children, root, default_index });
            Some(ColorClassification { plan, expression: expr.clone(), colors: builder.colors })
        })
    }
}

impl ColorClassification {
    fn flat_cases(&self) -> &Cases {
        match &self.expression.expr.node {
            Node::Match { cases, .. } => cases,
            _ => unreachable!("FlatMatch requires a Match expression"),
        }
    }

    fn flat_labels(&self) -> &[f64] {
        match &self.expression.expr.node {
            Node::Step { labels, .. } => labels,
            _ => unreachable!("FlatStep requires a Step expression"),
        }
    }

    /// Branch colors in declaration order. When the rule can fall back to the
    /// property default (such as invalid `step` inputs or runtime errors in
    /// `case` tests), the last entry is the property default color.
    pub fn palette(&self) -> &[Color] {
        &self.colors
    }

    /// Whether indices can be reused for the same inputs, independent of color.
    /// The mapping includes grouped match labels, thresholds, predicates, and
    /// the order of the branches.
    pub fn same_classes(&self, other: &Self) -> bool {
        if self.colors.len() != other.colors.len() {
            return false;
        }
        match (&self.plan, &other.plan) {
            (Plan::FlatMatch(a), Plan::FlatMatch(b)) => a == b && self.flat_cases() == other.flat_cases(),
            (Plan::FlatStep(a), Plan::FlatStep(b)) => a == b && self.flat_labels() == other.flat_labels(),
            (Plan::Tree(a), Plan::Tree(b)) => {
                if a.default_index != b.default_index {
                    return false;
                }
                let mut seen = Vec::new();
                same_tree_node(&self.expression.expr, a, a.root, &other.expression.expr, b, b.root, &mut seen)
            }
            _ => false,
        }
    }

    /// Index into [Self::palette] for this feature. Missing or invalid inputs
    /// select the same fallback as normal property evaluation.
    pub fn classify(&self, feature: &Feature) -> usize {
        match &self.plan {
            Plan::FlatMatch(input) => {
                let fallback = self.colors.len() - 1;
                self.flat_cases().find(input.read(feature)).unwrap_or(fallback)
            }
            Plan::FlatStep(input) => {
                let fallback = self.colors.len() - 1;
                step_index(self.flat_labels(), input.read(feature)).unwrap_or(fallback)
            }
            Plan::Tree(plan) => {
                let eval_ctx = EvalContext::new(feature);
                let tree = TreeContext::new(&eval_ctx);
                eval_tree(&self.expression.expr, plan, plan.root, feature, &tree)
            }
        }
    }
}

#[inline]
fn step_index(labels: &[f64], value: PropertyRef<'_>) -> Option<usize> {
    match value {
        PropertyRef::Number(n) if !n.is_nan() => Some(step_index_f64(labels, n)),
        _ => None,
    }
}

#[inline]
fn step_index_f64(labels: &[f64], n: f64) -> usize {
    if n <= labels[0] {
        0
    } else if n >= labels[labels.len() - 1] {
        labels.len() - 1
    } else {
        labels.partition_point(|&v| v <= n).saturating_sub(1)
    }
}

fn eval_tree(expr: &Expr, plan: &TreePlan, node_idx: usize, feature: &Feature, tree: &TreeContext<'_>) -> usize {
    let default_idx = || plan.default_index.expect("fallible node requires default_index");
    match (&expr.node, &plan.nodes[node_idx]) {
        (_, PlanNode::Leaf(color_idx)) => *color_idx,
        (Node::Match { input, cases, outputs, otherwise }, PlanNode::Match { direct, children_start }) => {
            let branch = if let Some(direct) = direct {
                cases.find(direct.read(feature))
            } else {
                let Ok(value) = input.eval(tree) else { return default_idx() };
                cases.find(PropertyRef::from(&value))
            };
            let (child_expr, offset) = match branch {
                Some(i) => (&outputs[i], i),
                None => (&**otherwise, outputs.len()),
            };
            eval_tree(child_expr, plan, plan.children[children_start + offset], feature, tree)
        }
        (Node::Step { input, labels, outputs, .. }, PlanNode::Step { direct, children_start }) => {
            let idx = if let Some(direct) = direct {
                let Some(i) = step_index(labels, direct.read(feature)) else { return default_idx() };
                i
            } else {
                let Ok(n) = input.eval_number(tree) else { return default_idx() };
                if n.is_nan() {
                    return default_idx();
                }
                step_index_f64(labels, n)
            };
            eval_tree(&outputs[idx], plan, plan.children[children_start + idx], feature, tree)
        }
        (Node::Case { branches, otherwise }, PlanNode::Case { children_start }) => {
            for (i, (test, out)) in branches.iter().enumerate() {
                match test.eval(tree) {
                    Ok(v) if v.is_truthy() => {
                        return eval_tree(out, plan, plan.children[children_start + i], feature, tree);
                    }
                    Ok(_) => {}
                    Err(_) => return default_idx(),
                }
            }
            eval_tree(otherwise, plan, plan.children[children_start + branches.len()], feature, tree)
        }
        (Node::Step { outputs, .. }, PlanNode::Forward(child)) => eval_tree(&outputs[0], plan, *child, feature, tree),
        (Node::Let { bindings, result }, PlanNode::Forward(child)) => {
            let _scope = BindingScope::enter(tree, bindings);
            eval_tree(result, plan, *child, feature, tree)
        }
        _ => unreachable!("TreePlan structure matches expression AST"),
    }
}

fn same_tree_node(
    a_expr: &Expr,
    a_plan: &TreePlan,
    a_idx: usize,
    b_expr: &Expr,
    b_plan: &TreePlan,
    b_idx: usize,
    seen: &mut Vec<(*const Expr, *const Expr)>,
) -> bool {
    match (&a_plan.nodes[a_idx], &b_plan.nodes[b_idx]) {
        (PlanNode::Leaf(a), PlanNode::Leaf(b)) => a == b,
        (
            PlanNode::Match { direct: a_direct, children_start: a_start },
            PlanNode::Match { direct: b_direct, children_start: b_start },
        ) => {
            let (
                Node::Match { input: a_in, cases: a_cases, outputs: a_out, otherwise: a_else },
                Node::Match { input: b_in, cases: b_cases, outputs: b_out, otherwise: b_else },
            ) = (&a_expr.node, &b_expr.node)
            else {
                return false;
            };
            if a_cases != b_cases || a_out.len() != b_out.len() {
                return false;
            }
            let same_input = match (a_direct, b_direct) {
                (Some(ai), Some(bi)) => ai == bi,
                (None, None) => same_expr(a_in, b_in, seen),
                _ => false,
            };
            if !same_input {
                return false;
            }
            for i in 0..a_out.len() {
                if !same_tree_node(
                    &a_out[i],
                    a_plan,
                    a_plan.children[a_start + i],
                    &b_out[i],
                    b_plan,
                    b_plan.children[b_start + i],
                    seen,
                ) {
                    return false;
                }
            }
            same_tree_node(
                a_else,
                a_plan,
                a_plan.children[a_start + a_out.len()],
                b_else,
                b_plan,
                b_plan.children[b_start + b_out.len()],
                seen,
            )
        }
        (
            PlanNode::Step { direct: a_direct, children_start: a_start },
            PlanNode::Step { direct: b_direct, children_start: b_start },
        ) => {
            let (
                Node::Step { input: a_in, labels: a_labels, outputs: a_out, .. },
                Node::Step { input: b_in, labels: b_labels, outputs: b_out, .. },
            ) = (&a_expr.node, &b_expr.node)
            else {
                return false;
            };
            if !same_f64_slice(a_labels, b_labels) || a_out.len() != b_out.len() {
                return false;
            }
            let same_input = match (a_direct, b_direct) {
                (Some(ai), Some(bi)) => ai == bi,
                (None, None) => same_expr(a_in, b_in, seen),
                _ => false,
            };
            if !same_input {
                return false;
            }
            (0..a_out.len()).all(|i| {
                same_tree_node(
                    &a_out[i],
                    a_plan,
                    a_plan.children[a_start + i],
                    &b_out[i],
                    b_plan,
                    b_plan.children[b_start + i],
                    seen,
                )
            })
        }
        (PlanNode::Case { children_start: a_start }, PlanNode::Case { children_start: b_start }) => {
            let (Node::Case { branches: a_br, otherwise: a_else }, Node::Case { branches: b_br, otherwise: b_else }) =
                (&a_expr.node, &b_expr.node)
            else {
                return false;
            };
            if a_br.len() != b_br.len() {
                return false;
            }
            for i in 0..a_br.len() {
                if !same_expr(&a_br[i].0, &b_br[i].0, seen)
                    || !same_tree_node(
                        &a_br[i].1,
                        a_plan,
                        a_plan.children[a_start + i],
                        &b_br[i].1,
                        b_plan,
                        b_plan.children[b_start + i],
                        seen,
                    )
                {
                    return false;
                }
            }
            same_tree_node(
                a_else,
                a_plan,
                a_plan.children[a_start + a_br.len()],
                b_else,
                b_plan,
                b_plan.children[b_start + b_br.len()],
                seen,
            )
        }
        (PlanNode::Forward(a_child), PlanNode::Forward(b_child)) => match (&a_expr.node, &b_expr.node) {
            (Node::Step { outputs: a_out, .. }, Node::Step { outputs: b_out, .. }) => {
                same_tree_node(&a_out[0], a_plan, *a_child, &b_out[0], b_plan, *b_child, seen)
            }
            (Node::Let { result: a_res, .. }, Node::Let { result: b_res, .. }) => {
                same_tree_node(a_res, a_plan, *a_child, b_res, b_plan, *b_child, seen)
            }
            _ => false,
        },
        _ => false,
    }
}

fn same_f64_slice(a: &[f64], b: &[f64]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())
}

fn same_expr_slice(a: &[Expr], b: &[Expr], seen: &mut Vec<(*const Expr, *const Expr)>) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_expr(x, y, seen))
}

fn same_opt_expr(a: &Option<Expr>, b: &Option<Expr>, seen: &mut Vec<(*const Expr, *const Expr)>) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => same_expr(x, y, seen),
        (None, None) => true,
        _ => false,
    }
}

fn same_opt_box_expr(
    a: &Option<alloc::boxed::Box<Expr>>,
    b: &Option<alloc::boxed::Box<Expr>>,
    seen: &mut Vec<(*const Expr, *const Expr)>,
) -> bool {
    match (a, b) {
        (Some(x), Some(y)) => same_expr(x, y, seen),
        (None, None) => true,
        _ => false,
    }
}

fn same_format_section(a: &FormatSection, b: &FormatSection, seen: &mut Vec<(*const Expr, *const Expr)>) -> bool {
    same_expr(&a.content, &b.content, seen)
        && same_opt_expr(&a.scale, &b.scale, seen)
        && same_opt_expr(&a.font, &b.font, seen)
        && same_opt_expr(&a.text_color, &b.text_color, seen)
        && same_opt_expr(&a.vertical_align, &b.vertical_align, seen)
}

/// Conservative structural equality on pure-feature selector/condition expressions.
fn same_expr(a: &Expr, b: &Expr, seen: &mut Vec<(*const Expr, *const Expr)>) -> bool {
    if a.ty != b.ty {
        return false;
    }
    match (&a.node, &b.node) {
        (Node::Literal(x), Node::Literal(y)) => x.structural_eq(y),
        (Node::Compound { name: an, args: aa, .. }, Node::Compound { name: bn, args: ba, .. }) => {
            an == bn && same_expr_slice(aa, ba, seen)
        }
        (Node::Assertion { args: aa, .. }, Node::Assertion { args: ba, .. })
        | (Node::Coercion { args: aa, .. }, Node::Coercion { args: ba, .. })
        | (Node::Coalesce(aa), Node::Coalesce(ba))
        | (Node::Semiliteral(aa), Node::Semiliteral(ba)) => same_expr_slice(aa, ba, seen),
        (Node::Let { result: ar, .. }, Node::Let { result: br, .. }) => same_expr(ar, br, seen),
        (Node::Var { bound: ab, .. }, Node::Var { bound: bb, .. }) => {
            let pair = (Arc::as_ptr(ab), Arc::as_ptr(bb));
            if pair.0 == pair.1 || seen.contains(&pair) {
                return true;
            }
            seen.push(pair);
            same_expr(ab, bb, seen)
        }
        (Node::At { index: ai, input: ax, .. }, Node::At { index: bi, input: bx, .. }) => {
            same_expr(ai, bi, seen) && same_expr(ax, bx, seen)
        }
        (Node::In { needle: an, haystack: ah, .. }, Node::In { needle: bn, haystack: bh, .. }) => {
            same_expr(an, bn, seen) && same_expr(ah, bh, seen)
        }
        (
            Node::IndexOf { needle: an, haystack: ah, from: af, .. },
            Node::IndexOf { needle: bn, haystack: bh, from: bf, .. },
        ) => same_expr(an, bn, seen) && same_expr(ah, bh, seen) && same_opt_box_expr(af, bf, seen),
        (Node::Slice { input: ax, begin: ab, end: ae, .. }, Node::Slice { input: bx, begin: bb, end: be, .. }) => {
            same_expr(ax, bx, seen) && same_expr(ab, bb, seen) && same_opt_box_expr(ae, be, seen)
        }
        (Node::Length { input: ax, .. }, Node::Length { input: bx, .. }) | (Node::Image(ax), Node::Image(bx)) => {
            same_expr(ax, bx, seen)
        }
        (Node::Case { branches: ab, otherwise: ao }, Node::Case { branches: bb, otherwise: bo }) => {
            ab.len() == bb.len()
                && ab.iter().zip(bb).all(|((at, av), (bt, bv))| same_expr(at, bt, seen) && same_expr(av, bv, seen))
                && same_expr(ao, bo, seen)
        }
        (
            Node::Match { input: ai, cases: ac, outputs: ao, otherwise: ae },
            Node::Match { input: bi, cases: bc, outputs: bo, otherwise: be },
        ) => ac == bc && same_expr(ai, bi, seen) && same_expr_slice(ao, bo, seen) && same_expr(ae, be, seen),
        (
            Node::Step { input: ai, labels: al, outputs: ao, .. },
            Node::Step { input: bi, labels: bl, outputs: bo, .. },
        ) => same_f64_slice(al, bl) && same_expr(ai, bi, seen) && same_expr_slice(ao, bo, seen),
        (Node::Interpolate(ai), Node::Interpolate(bi)) => {
            ai.space == bi.space
                && ai.interpolation == bi.interpolation
                && same_f64_slice(&ai.labels, &bi.labels)
                && same_expr(&ai.input, &bi.input, seen)
                && same_expr_slice(&ai.outputs, &bi.outputs, seen)
        }
        (
            Node::Comparison { op: ao, lhs: al, rhs: ar, collator: ac, .. },
            Node::Comparison { op: bo, lhs: bl, rhs: br, collator: bc, .. },
        ) => ao == bo && same_expr(al, bl, seen) && same_expr(ar, br, seen) && same_opt_box_expr(ac, bc, seen),
        (Node::FixedCollator(ac), Node::FixedCollator(bc)) => {
            ac.case_sensitive == bc.case_sensitive
                && ac.diacritic_sensitive == bc.diacritic_sensitive
                && ac.locale == bc.locale
        }
        (
            Node::Collator { case_sensitive: ac, diacritic_sensitive: ad, locale: al },
            Node::Collator { case_sensitive: bc, diacritic_sensitive: bd, locale: bl },
        ) => same_expr(ac, bc, seen) && same_expr(ad, bd, seen) && same_opt_box_expr(al, bl, seen),
        (Node::Format(af), Node::Format(bf)) => {
            af.len() == bf.len() && af.iter().zip(bf).all(|(x, y)| same_format_section(x, y, seen))
        }
        (
            Node::NumberFormat { number: an, locale: al, currency: ac, unit: au, min: amin, max: amax, .. },
            Node::NumberFormat { number: bn, locale: bl, currency: bc, unit: bu, min: bmin, max: bmax, .. },
        ) => {
            same_expr(an, bn, seen)
                && same_opt_box_expr(al, bl, seen)
                && same_opt_box_expr(ac, bc, seen)
                && same_opt_box_expr(au, bu, seen)
                && same_opt_box_expr(amin, bmin, seen)
                && same_opt_box_expr(amax, bmax, seen)
        }
        (Node::GlobalState(ak), Node::GlobalState(bk)) => ak == bk,
        // Spatial nodes depend on GEOMETRY and never occur inside pure-feature classifiers.
        (Node::Within { .. }, _) | (Node::Distance { .. }, _) => false,
        (Node::Literal(_), _)
        | (Node::Compound { .. }, _)
        | (Node::Assertion { .. }, _)
        | (Node::Coercion { .. }, _)
        | (Node::Let { .. }, _)
        | (Node::Var { .. }, _)
        | (Node::At { .. }, _)
        | (Node::In { .. }, _)
        | (Node::IndexOf { .. }, _)
        | (Node::Slice { .. }, _)
        | (Node::Length { .. }, _)
        | (Node::Case { .. }, _)
        | (Node::Match { .. }, _)
        | (Node::Coalesce(_), _)
        | (Node::Step { .. }, _)
        | (Node::Interpolate(_), _)
        | (Node::Comparison { .. }, _)
        | (Node::FixedCollator(_), _)
        | (Node::Collator { .. }, _)
        | (Node::Format(_), _)
        | (Node::NumberFormat { .. }, _)
        | (Node::Image(_), _)
        | (Node::GlobalState(_), _)
        | (Node::Semiliteral(_), _) => false,
    }
}
