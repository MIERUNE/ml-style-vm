//! A zoom curve whose nonconstant stops select colors with the same branches.
//! The VM selects an arm once. At a fixed zoom it selects a precomputed color.
use super::{Bin, Boolean, Cases, Choice, Expr, Lowering, MAX_STRING_IDS, Node, NodeId, Op, Value, literal};
use crate::{color::Color, expr::InterpolateNode};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

fn color(expr: &Expr) -> Option<Color> {
    let Value::Color(c) = literal(expr)? else { return None };
    Some(**c)
}

#[derive(Clone, Copy)]
enum AlphaMod<'a> {
    Keep,
    Set(f64),
    Scale(f64),
    ScaleCase(&'a Expr),
}

fn apply_alpha(c: Color, new_alpha: f64) -> Option<Color> {
    let [r, g, b, _] = c.rgba();
    let (r255, g255, b255) = (r * 255.0, g * 255.0, b * 255.0);
    if !(0.0..=255.0).contains(&r255)
        || !(0.0..=255.0).contains(&g255)
        || !(0.0..=255.0).contains(&b255)
        || !(0.0..=1.0).contains(&new_alpha)
    {
        return None;
    }
    Some(Color::new(r255 / 255.0, g255 / 255.0, b255 / 255.0, new_alpha))
}

fn valid_scale(e: &Expr) -> Option<f64> {
    let Value::Number(k) = literal(e)? else { return None };
    (k.is_finite() && *k >= 0.0).then_some(*k)
}

fn is_scale_case(e: &Expr) -> bool {
    let Node::Case { branches, otherwise } = &e.node else { return false };
    !branches.is_empty()
        && branches.len() <= 8
        && valid_scale(otherwise).is_some()
        && branches.iter().all(|(_, v)| valid_scale(v).is_some())
}

impl AlphaMod<'_> {
    fn apply_at(self, c: Color, alpha_idx: usize) -> Option<Color> {
        match self {
            Self::Keep => Some(c),
            Self::Set(a) => apply_alpha(c, a),
            Self::Scale(k) => apply_alpha(c, c.rgba()[3] * k),
            Self::ScaleCase(e) => {
                let Node::Case { branches, otherwise } = &e.node else { return None };
                let out = branches.get(alpha_idx).map_or(otherwise.as_ref(), |(_, v)| v);
                apply_alpha(c, c.rgba()[3] * valid_scale(out)?)
            }
        }
    }
}

fn channel_of(expr: &Expr, target: &Arc<Expr>, channel: f64) -> bool {
    matches!(
        &expr.node,
        Node::At { index, input, .. }
            if matches!(literal(index), Some(Value::Number(n)) if *n == channel)
                && matches!(&input.node, Node::Var { bound, .. } if Arc::ptr_eq(bound, target))
    )
}

// Recognize `["let", c, ["to-rgba", inner], ["rgba", at(0,c), at(1,c), at(2,c), alpha]]`
// where `alpha` is a literal or `at(3, c) * (literal | case-of-literals)`.
fn unwrap_alpha_let(expr: &Expr) -> (&Expr, AlphaMod<'_>) {
    let Node::Let { bindings, result } = &expr.node else { return (expr, AlphaMod::Keep) };
    let [binding] = bindings.as_slice() else { return (expr, AlphaMod::Keep) };
    let Node::Compound { name: "to-rgba", args: to_rgba_args, .. } = &binding.expression.node else {
        return (expr, AlphaMod::Keep);
    };
    let [inner] = to_rgba_args.as_ref() else { return (expr, AlphaMod::Keep) };
    let Node::Compound { name: "rgba", args: rgba_args, .. } = &result.node else {
        return (expr, AlphaMod::Keep);
    };
    let [r, g, b, a] = rgba_args.as_ref() else { return (expr, AlphaMod::Keep) };
    let target = &binding.expression;
    if !channel_of(r, target, 0.0) || !channel_of(g, target, 1.0) || !channel_of(b, target, 2.0) {
        return (expr, AlphaMod::Keep);
    }
    if let Some(Value::Number(alpha)) = literal(a)
        && (0.0..=1.0).contains(alpha)
    {
        return (inner, AlphaMod::Set(*alpha));
    }
    if let Node::Compound { name: "*", args, .. } = &a.node
        && let [x, y] = args.as_ref()
    {
        let factor = if channel_of(x, target, 3.0) {
            Some(y)
        } else if channel_of(y, target, 3.0) {
            Some(x)
        } else {
            None
        };
        if let Some(f) = factor {
            if let Some(k) = valid_scale(f) {
                return (inner, AlphaMod::Scale(k));
            }
            if is_scale_case(f) {
                return (inner, AlphaMod::ScaleCase(f));
            }
        }
    }
    (expr, AlphaMod::Keep)
}

const MAX_COLOR_DEPTH: usize = 12;
const MAX_COLOR_PATHS: usize = 256;

fn arm(stop: &Expr, index: usize) -> &Expr {
    match &stop.node {
        Node::Match { outputs, otherwise, .. } => outputs.get(index).unwrap_or(otherwise),
        Node::Case { branches, otherwise } => branches.get(index).map_or(otherwise, |(_, value)| value),
        _ => stop,
    }
}

#[cfg_attr(target_arch = "wasm32", inline(never))]
fn has_guard(nodes: &[Op], id: NodeId, fuel: &mut usize) -> bool {
    if *fuel == 0 {
        return true;
    }
    *fuel -= 1;
    match &nodes[id] {
        Op::Guard(..) => true,
        Op::Const(_) | Op::Load(..) | Op::Truthy { .. } | Op::Local => false,
        Op::Unary(_, x) | Op::Lookup(x, _) => has_guard(nodes, *x, fuel),
        Op::Binary(_, a, b) => has_guard(nodes, *a, fuel) || has_guard(nodes, *b, fuel),
        Op::If(c, t, f) | Op::Lerp { from: c, factor: t, to: f } | Op::Bind { value: c, local: t, body: f } => {
            has_guard(nodes, *c, fuel) || has_guard(nodes, *t, fuel) || has_guard(nodes, *f, fuel)
        }
    }
}

// True when two IR expressions fail runtime guards on the exact same inputs,
// differing at most in literal comparison thresholds (e.g. `x > 10` vs `x > 20`).
#[cfg_attr(target_arch = "wasm32", inline(never))]
fn guard_equiv(nodes: &[Op], a: NodeId, b: NodeId, fuel: &mut usize) -> bool {
    if *fuel == 0 {
        return false;
    }
    *fuel -= 1;
    match (&nodes[a], &nodes[b]) {
        (Op::Const(x), Op::Const(y)) => x.to_bits() == y.to_bits(),
        (Op::Load(i, j), Op::Load(k, l)) => (i, j) == (k, l),
        (Op::Truthy { slot: i, empty: x }, Op::Truthy { slot: j, empty: y }) => i == j && x.to_bits() == y.to_bits(),
        (Op::Lookup(x, l), Op::Lookup(y, r)) => l.same(r) && guard_equiv(nodes, *x, *y, fuel),
        (Op::Binary(Bin::Compare(o1), x1, y1), Op::Binary(Bin::Compare(o2), x2, y2)) if o1 == o2 => {
            if matches!(nodes[*y1], Op::Const(_)) && matches!(nodes[*y2], Op::Const(_)) {
                return guard_equiv(nodes, *x1, *x2, fuel);
            }
            if matches!(nodes[*x1], Op::Const(_)) && matches!(nodes[*x2], Op::Const(_)) {
                return guard_equiv(nodes, *y1, *y2, fuel);
            }
            guard_equiv(nodes, *x1, *x2, fuel) && guard_equiv(nodes, *y1, *y2, fuel)
        }
        (Op::Binary(o1, x1, y1), Op::Binary(o2, x2, y2)) if o1 == o2 => {
            guard_equiv(nodes, *x1, *x2, fuel) && guard_equiv(nodes, *y1, *y2, fuel)
        }
        (Op::Unary(u1, x1), Op::Unary(u2, x2)) if u1 == u2 => guard_equiv(nodes, *x1, *x2, fuel),
        (Op::If(c1, t1, f1), Op::If(c2, t2, f2)) => {
            let cond_ok = if !has_guard(nodes, *t1, fuel)
                && !has_guard(nodes, *f1, fuel)
                && !has_guard(nodes, *t2, fuel)
                && !has_guard(nodes, *f2, fuel)
            {
                guard_equiv(nodes, *c1, *c2, fuel)
            } else {
                super::ir::same(nodes, &nodes[*c1], &nodes[*c2])
            };
            cond_ok && guard_equiv(nodes, *t1, *t2, fuel) && guard_equiv(nodes, *f1, *f2, fuel)
        }
        (Op::Guard(c1, v1), Op::Guard(c2, v2)) => {
            guard_equiv(nodes, *c1, *c2, fuel) && guard_equiv(nodes, *v1, *v2, fuel)
        }
        _ => false,
    }
}

#[derive(Debug)]
pub(super) enum Ramp {
    Position(Arc<InterpolateNode>),
    // Precomputed per-stop colors stored flat: slot `i` occupies `colors[i * stops..(i + 1) * stops]`.
    Matched(Arc<InterpolateNode>, Box<[Color]>),
}

pub(crate) enum Palette<'a> {
    Direct,
    Prepared(&'a [Arc<Color>]),
    Scan(&'a mut ScanColors),
    Reuse(&'a mut Option<Arc<Color>>),
}

/// Local to one selector. A slot is populated only when that arm is used.
#[derive(Default)]
pub(crate) struct ScanColors(Vec<Option<(u64, Arc<Color>)>>);

impl ScanColors {
    pub(super) fn sample(&mut self, ramp: &Ramp, z: f64, x: f64) -> Option<Arc<Color>> {
        let Ramp::Matched(n, colors) = ramp else { return ramp.sample(z, x).map(Arc::new) };
        let stride = n.outputs.len();
        let index = x as usize;
        if let Some(Some((zoom, color))) = self.0.get(index)
            && *zoom == z.to_bits()
        {
            return Some(color.clone());
        }
        let color = ramp.sample(z, x)?;
        if self.0.is_empty() {
            self.0.resize(colors.len() / stride, None);
        }
        if let Some((zoom, slot)) = &mut self.0[index]
            && let Some(dst) = Arc::get_mut(slot)
        {
            *zoom = z.to_bits();
            *dst = color;
            return Some(slot.clone());
        }
        let arc = Arc::new(color);
        self.0[index] = Some((z.to_bits(), arc.clone()));
        Some(arc)
    }
}

impl Ramp {
    pub(super) fn sample(&self, z: f64, x: f64) -> Option<Color> {
        match self {
            Self::Position(n) => n.color_ramp()?.sample(x, &mut 0).ok(),
            Self::Matched(n, colors) => {
                let stride = n.outputs.len();
                let base = (x as usize).checked_mul(stride)?;
                let stops = colors.get(base..base + stride)?;
                Some(Interval::new(n, z)?.sample(n, stops))
            }
        }
    }

    pub(super) fn palette(&self, z: f64) -> Option<Arc<[Arc<Color>]>> {
        let Self::Matched(n, colors) = self else { return None };
        let stride = n.outputs.len();
        let interval = Interval::new(n, z)?;
        Some(colors.chunks_exact(stride).map(|stops| Arc::new(interval.sample(n, stops))).collect())
    }
}

struct Interval {
    lower: usize,
    upper: Option<(usize, f64)>,
}

impl Interval {
    fn new(n: &InterpolateNode, z: f64) -> Option<Self> {
        if z.is_nan() {
            return None;
        }
        let last = n.labels.len().checked_sub(1)?;
        if z <= n.labels[0] {
            return Some(Self { lower: 0, upper: None });
        }
        if z >= n.labels[last] {
            return Some(Self { lower: last, upper: None });
        }
        let i = n.labels.partition_point(|&label| label <= z).checked_sub(1)?;
        Some(Self { lower: i, upper: Some((i + 1, n.factor(z, i))) })
    }

    fn sample(&self, n: &InterpolateNode, stops: &[Color]) -> Color {
        let a = stops[self.lower];
        let Some((upper, t)) = self.upper else { return a };
        Color::interpolate(&a, &stops[upper], t, n.space)
    }
}

// Some stops omit trailing arms. The larger table can dispatch for both
// only if all labels of every retained arm still map to that exact arm.
fn compatible(full: &Cases, subset: &Cases, arms: usize) -> bool {
    if full == subset {
        return true;
    }
    match (full, subset) {
        (Cases::Strings(a), Cases::Strings(b)) => a.iter().filter(|(_, i)| (*i as usize) < arms).eq(b.iter()),
        (Cases::Numbers(a), Cases::Numbers(b)) => a.iter().filter(|(_, i)| (*i as usize) < arms).eq(b.iter()),
        _ => false,
    }
}

impl Lowering<'_> {
    fn alpha_selector(&mut self, mods: &[AlphaMod<'_>]) -> Option<Option<(NodeId, usize)>> {
        let mut first_tests: Option<Vec<NodeId>> = None;
        for m in mods {
            let AlphaMod::ScaleCase(e) = m else { continue };
            let Node::Case { branches, .. } = &e.node else { return None };
            let tests = branches
                .iter()
                .enumerate()
                .map(
                    |(j, (test, _))| {
                        if j == 0 { self.lower(test, Boolean) } else { self.lower_conditional(test, Boolean) }
                    },
                )
                .collect::<Option<Vec<_>>>()?;
            if let Some(expected) = &first_tests {
                if expected.len() != tests.len() || !expected.iter().zip(&tests).all(|(&a, &b)| self.arena.same(a, b)) {
                    return None;
                }
            } else {
                first_tests = Some(tests);
            }
        }
        let Some(tests) = first_tests else { return Some(None) };
        let count = tests.len();
        let mut idx = self.arena.lit(count as f64);
        for (i, test) in tests.into_iter().enumerate().rev() {
            idx = self.arena.branch(test, self.arena.lit(i as f64), idx);
        }
        Some(Some((idx, count + 1)))
    }

    pub(super) fn color_ramp(&mut self, n: &Arc<InterpolateNode>) -> Option<(NodeId, Ramp)> {
        if n.labels.len() > 1 && n.color_ramp().is_some() {
            return Some((self.lower(&n.input, super::Number)?, Ramp::Position(n.clone())));
        }
        if n.input.compound_name() != Some("zoom") || !(2..=32).contains(&n.labels.len()) {
            return None;
        }
        let unwrapped: Vec<_> = n.outputs.iter().map(|s| unwrap_alpha_let(s)).collect();
        let bases: Vec<_> = unwrapped.iter().map(|(b, _)| *b).collect();
        let mods: Vec<_> = unwrapped.iter().map(|(_, m)| *m).collect();
        let alpha_sel = self.alpha_selector(&mods)?;
        let n_alphas = alpha_sel.map_or(1, |(_, count)| count);
        let stride = n.outputs.len();
        let mut colors = Vec::new();
        let mut slots = 0usize;
        let color_ir = self.color_branch(&bases, 0, &mut |lower, leaf| {
            if slots >= MAX_COLOR_PATHS {
                return None;
            }
            let slot = slots as f64;
            slots += 1;
            for a in 0..n_alphas {
                for (&c, &alpha) in leaf.iter().zip(&mods) {
                    colors.push(alpha.apply_at(c, a)?);
                }
            }
            Some(lower.arena.lit(slot))
        })?;
        debug_assert_eq!(colors.len(), slots * n_alphas * stride);
        let ir = match alpha_sel {
            Some((alpha_ir, n_a)) => {
                self.arena.bin(Bin::Add, self.arena.bin(Bin::Mul, color_ir, self.arena.lit(n_a as f64)), alpha_ir)
            }
            None => color_ir,
        };
        Some((ir, Ramp::Matched(n.clone(), colors.into_boxed_slice())))
    }

    fn color_choices(
        &mut self,
        bases: &[&Expr],
        mods: &[AlphaMod<'_>],
        sample: &mut dyn FnMut(&[Color], usize) -> Option<Color>,
    ) -> Option<NodeId> {
        let alpha_sel = self.alpha_selector(mods)?;
        let Some((alpha_ir, n_alphas)) = alpha_sel else {
            return self
                .color_branch(bases, 0, &mut |lower, leaf| lower.constant(Choice, &Value::color(sample(leaf, 0)?)));
        };
        let mut table = Vec::new();
        let mut slots = 0usize;
        let color_ir = self.color_branch(bases, 0, &mut |lower, leaf| {
            if slots >= MAX_COLOR_PATHS {
                return None;
            }
            let slot = slots as f64;
            slots += 1;
            for a in 0..n_alphas {
                table.push(Value::color(sample(leaf, a)?));
            }
            Some(lower.arena.lit(slot))
        })?;
        let base_lit = self.inputs.literals.len();
        self.inputs.literals.extend(table);
        let idx =
            self.arena.bin(Bin::Add, self.arena.bin(Bin::Mul, color_ir, self.arena.lit(n_alphas as f64)), alpha_ir);
        Some(if base_lit == 0 { idx } else { self.arena.bin(Bin::Add, self.arena.lit(base_lit as f64), idx) })
    }

    pub(super) fn color_match(&mut self, n: &InterpolateNode, zoom: f64) -> Option<NodeId> {
        if n.input.compound_name() != Some("zoom") || !(2..=32).contains(&n.labels.len()) {
            return None;
        }
        let interval = Interval::new(n, zoom)?;
        let unwrapped: Vec<_> = n.outputs.iter().map(|s| unwrap_alpha_let(s)).collect();
        let bases: Vec<_> = unwrapped.iter().map(|(b, _)| *b).collect();
        let mods: Vec<_> = unwrapped.iter().map(|(_, m)| *m).collect();
        self.color_choices(&bases, &mods, &mut |leaf, alpha_idx| {
            let a = mods[interval.lower].apply_at(leaf[interval.lower], alpha_idx)?;
            let Some((upper, t)) = interval.upper else { return Some(a) };
            let b = mods[upper].apply_at(leaf[upper], alpha_idx)?;
            Some(Color::interpolate(&a, &b, t, n.space))
        })
    }

    pub(super) fn alpha_color(&mut self, e: &Expr) -> Option<NodeId> {
        let (base, alpha) = unwrap_alpha_let(e);
        if matches!(alpha, AlphaMod::Keep) {
            return None;
        }
        self.color_choices(&[base], &[alpha], &mut |leaf, alpha_idx| alpha.apply_at(leaf[0], alpha_idx))
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn color_branch(
        &mut self,
        stops: &[&Expr],
        depth: usize,
        result: &mut dyn FnMut(&mut Self, &[Color]) -> Option<NodeId>,
    ) -> Option<NodeId> {
        // A missing arm can reuse an entire nested fallback. Charge each
        // expansion to the same budget as ordinary expression lowering.
        self.inputs.count_node()?;
        let dynamic: Vec<usize> =
            stops.iter().enumerate().filter_map(|(k, s)| color(s).is_none().then_some(k)).collect();
        if dynamic.is_empty() {
            let mut leaf = Vec::with_capacity(stops.len());
            for s in stops {
                leaf.push(color(s)?);
            }
            return result(self, &leaf);
        }
        if depth >= MAX_COLOR_DEPTH {
            return None;
        }
        let full_idx = *dynamic.iter().max_by_key(|&&k| match &stops[k].node {
            Node::Match { cases, .. } => cases.len(),
            Node::Case { branches, .. } => branches.len(),
            _ => 0,
        })?;
        let full = stops[full_idx];
        enum Selector<'a> {
            Match((NodeId, NodeId), &'a Cases),
            Case(Vec<NodeId>),
        }
        let mut step_mask = alloc::vec![false; stops.len()];
        step_mask[full_idx] = true;
        let (selector, count) = match &full.node {
            Node::Match { input, cases, outputs, .. } if cases.len() <= MAX_STRING_IDS && outputs.len() <= 64 => {
                let selector = self.match_input(input, cases)?;
                let mut all_matched = true;
                for &k in &dynamic {
                    if k == full_idx {
                        continue;
                    }
                    if let Node::Match { input, cases: labels, outputs: arms, .. } = &stops[k].node
                        && compatible(cases, labels, arms.len())
                        && let Some((tag, value)) = self.match_input(input, cases)
                        && self.arena.same(selector.0, tag)
                        && self.arena.same(selector.1, value)
                    {
                        step_mask[k] = true;
                    } else {
                        all_matched = false;
                    }
                }
                if !all_matched {
                    let nodes = self.arena.nodes();
                    let mut fuel = 128;
                    if has_guard(&nodes, selector.0, &mut fuel) || has_guard(&nodes, selector.1, &mut fuel) {
                        return None;
                    }
                }
                (Selector::Match(selector, cases), outputs.len())
            }
            Node::Case { branches, .. } if branches.len() <= 64 => {
                let tests = branches
                    .iter()
                    .enumerate()
                    .map(|(j, (test, _))| {
                        if j == 0 && depth == 0 {
                            self.lower(test, Boolean)
                        } else {
                            self.lower_conditional(test, Boolean)
                        }
                    })
                    .collect::<Option<Vec<_>>>()?;
                let mut min_prefix = tests.len();
                let mut all_prefix = true;
                let mut all_guard_equiv = true;
                for &k in &dynamic {
                    if k == full_idx {
                        continue;
                    }
                    let Node::Case { branches: b2, .. } = &stops[k].node else {
                        all_prefix = false;
                        all_guard_equiv = false;
                        continue;
                    };
                    if b2.len() <= tests.len() {
                        let mut other = Vec::with_capacity(b2.len());
                        let mut ok = true;
                        for (j, (test, _)) in b2.iter().enumerate() {
                            let t = if j == 0 && depth == 0 {
                                self.lower(test, Boolean)
                            } else {
                                self.lower_conditional(test, Boolean)
                            };
                            match t {
                                Some(id) => other.push(id),
                                None => {
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            if tests.iter().zip(&other).all(|(&a, &b)| self.arena.same(a, b)) {
                                step_mask[k] = true;
                                min_prefix = min_prefix.min(other.len());
                                continue;
                            }
                            let nodes = self.arena.nodes();
                            if other.len() == tests.len()
                                && tests.iter().zip(&other).all(|(&a, &b)| {
                                    let mut fuel = 128;
                                    guard_equiv(&nodes, a, b, &mut fuel)
                                })
                            {
                                all_prefix = false;
                                continue;
                            }
                        }
                    }
                    all_prefix = false;
                    all_guard_equiv = false;
                }
                let nodes = self.arena.nodes();
                let mut any_guarded = false;
                for &t in &tests {
                    let mut fuel = 128;
                    if has_guard(&nodes, t, &mut fuel) {
                        any_guarded = true;
                        break;
                    }
                }
                drop(nodes);
                if any_guarded {
                    // Guarded tests must run under identical failure conditions across all stops.
                    if dynamic.len() != stops.len() {
                        return None;
                    }
                    if all_prefix && min_prefix == tests.len() {
                        // All stops have identical tests and guards.
                    } else if all_guard_equiv && branches.len() == 1 {
                        // Every stop has a single guard-equivalent branch (e.g. different numeric thresholds).
                        let mut stop_tests = Vec::with_capacity(stops.len());
                        let mut unique = Vec::new();
                        for (k, &s) in stops.iter().enumerate() {
                            let Node::Case { branches: b, .. } = &s.node else { return None };
                            let t = if k == full_idx {
                                tests[0]
                            } else if depth == 0 {
                                self.lower(&b[0].0, Boolean)?
                            } else {
                                self.lower_conditional(&b[0].0, Boolean)?
                            };
                            let idx = if let Some(p) = unique.iter().position(|&u| self.arena.same(u, t)) {
                                p
                            } else {
                                if unique.len() >= 3 {
                                    return None;
                                }
                                unique.push(t);
                                unique.len() - 1
                            };
                            stop_tests.push(idx);
                        }
                        let count = 1usize << unique.len();
                        let mut leaves = Vec::with_capacity(count);
                        let mut children = Vec::with_capacity(stops.len());
                        for bits in 0..count {
                            children.clear();
                            for (k, &s) in stops.iter().enumerate() {
                                let taken = (bits >> stop_tests[k]) & 1 != 0;
                                children.push(arm(s, usize::from(!taken)));
                            }
                            leaves.push(self.color_branch(&children, depth + 1, result)?);
                        }
                        for (pos, &cond) in unique.iter().enumerate().rev() {
                            let half = 1usize << pos;
                            for bits in 0..half {
                                leaves[bits] = self.arena.branch(cond, leaves[bits | half], leaves[bits]);
                            }
                        }
                        return Some(leaves[0]);
                    } else {
                        let nodes = self.arena.nodes();
                        if !all_prefix
                            || tests[min_prefix..].iter().any(|&t| {
                                let mut fuel = 128;
                                has_guard(&nodes, t, &mut fuel)
                            })
                        {
                            return None;
                        }
                    }
                }
                (Selector::Case(tests), branches.len())
            }
            _ => return None,
        };
        let mut children = Vec::with_capacity(stops.len());
        let mut branches = Vec::with_capacity(count + 1);
        for i in 0..=count {
            children.clear();
            for (k, &s) in stops.iter().enumerate() {
                children.push(if step_mask[k] { arm(s, i) } else { s });
            }
            branches.push(self.color_branch(&children, depth + 1, result)?);
        }
        let fallback = branches.pop()?;
        match selector {
            Selector::Match(input, cases) => self.dispatch_match(input, cases, &branches, fallback),
            Selector::Case(tests) => Some(
                tests
                    .into_iter()
                    .zip(branches)
                    .rev()
                    .fold(fallback, |rest, (test, value)| self.arena.branch(test, value, rest)),
            ),
        }
    }
}

#[cfg(feature = "archive")]
impl crate::archive::Wire for Ramp {
    fn put(&self, w: &mut crate::archive::Writer) -> crate::archive::Result<()> {
        match self {
            Self::Position(a) => {
                w.put(&0u8)?;
                w.put(a)
            }
            Self::Matched(a, b) => {
                w.put(&1u8)?;
                w.put(a)?;
                w.put(b)
            }
        }
    }

    fn get(r: &mut crate::archive::Reader<'_>) -> crate::archive::Result<Self> {
        match r.get::<u8>()? {
            0 => Ok(Self::Position(r.get()?)),
            1 => {
                let n: Arc<InterpolateNode> = r.get()?;
                let colors: Box<[Color]> = r.get()?;
                let stride = n.outputs.len();
                if stride < 2 || colors.is_empty() || !colors.len().is_multiple_of(stride) {
                    return Err(crate::archive::Corrupt);
                }
                Ok(Self::Matched(n, colors))
            }
            _ => Err(crate::archive::Corrupt),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{EvalContext, compile_expression, compiler::checks::feature};
    use serde_json::json;

    fn bits(v: &Value) -> [u64; 4] {
        let Value::Color(c) = v else { panic!("{v:?}") };
        c.premultiplied_rgba().map(f64::to_bits)
    }

    #[test]
    fn matched_colors_agree_at_stops_and_between_them() {
        let key = json!(["coalesce", ["get", "class"], "a"]);
        for op in ["interpolate", "interpolate-lab", "interpolate-hcl"] {
            let curve = json!([
                op,
                ["exponential", 1.2],
                ["zoom"],
                0,
                ["match", key, ["a", "b"], "#ff000000", "c", "yellow", "red"],
                4,
                ["match", key, ["a", "b"], "#1234", "c", "blue", "black"],
                8,
                ["match", key, ["a", "b"], "green", "c", "white", "#fff0"],
                10,
                "orange"
            ]);
            let e = compile_expression(&curve, &json!({"type":"color"}), None).unwrap();
            let vm = e.compiled.as_ref().unwrap();
            let mut scan = e.scan();
            for z in [-1., -0., 0., 1.5, 4f64.next_down(), 4., 4f64.next_up(), 7., 8., 9., 10., 11.] {
                let prepared = e.prepare_zoom(z);
                assert!(prepared.palette.is_some());
                for x in [json!(null), json!(false), json!(1), json!("a"), json!("b"), json!("c"), json!("other")] {
                    let f = feature(json!({"class":x}));
                    let mut ctx = EvalContext::new(&f);
                    ctx.environment.globals.zoom = z;
                    let expected = bits(&e.expr.evaluate(&ctx).unwrap());
                    assert_eq!(bits(&vm.eval(&ctx).unwrap()), expected);
                    assert_eq!(bits(&scan.evaluate(&ctx)), expected);
                    assert_eq!(bits(&prepared.try_evaluate(&ctx).unwrap()), expected);
                }
            }
            let mut ctx = EvalContext::default();
            let f = feature(json!({"class":"a"}));
            ctx.set_feature(&f);
            ctx.environment.globals.zoom = f64::NAN;
            assert!(vm.eval(&ctx).is_none());
            assert_eq!(scan.evaluate(&ctx).to_json(), e.evaluate(&ctx).to_json());
            assert_eq!(e.try_evaluate(&ctx).unwrap_err(), e.expr.evaluate(&ctx).unwrap_err());
        }
    }

    #[test]
    fn selectors_are_shared_across_zooms_but_nested_palettes_are_local() {
        let key = json!(["get", "class"]);
        let sub = json!(["match", ["get", "subclass"], "cable", "#ff000000", "blue"]);
        let curve = json!([
            "interpolate",
            ["linear"],
            ["zoom"],
            9,
            ["match", key, ["rail", "path"], sub, "extra", "red", "black"],
            15,
            ["match", key, ["rail", "path"], sub, "white"]
        ]);
        let e = compile_expression(&curve, &json!({"type":"color"}), None).unwrap();
        let a = e.prepare_zoom(10.);
        let b = e.prepare_zoom(14.);
        assert!(Arc::ptr_eq(a.program.as_ref().unwrap(), b.program.as_ref().unwrap()));
        assert!(!Arc::ptr_eq(a.palette.as_ref().unwrap(), b.palette.as_ref().unwrap()));
        assert!(Arc::ptr_eq(e.compiled.as_ref().unwrap(), a.program.as_ref().unwrap()));
        let mut bindings = crate::PreparedBindings::default();
        let mut ordinary = e.scan();
        for z in [10., 14., 9., 15., 10.] {
            for props in [
                json!({"class":"extra"}),
                json!({"class":"rail","subclass":"cable"}),
                json!({"class":"path"}),
                json!({"class":false}),
                json!({}),
            ] {
                let f = feature(props);
                let mut ctx = EvalContext::new(&f);
                ctx.environment.globals.zoom = z;
                let expected = bits(&e.expr.evaluate(&ctx).unwrap());
                assert_eq!(bits(&ordinary.evaluate(&ctx)), expected);
                assert_eq!(bits(&e.compiled.as_ref().unwrap().eval(&ctx).unwrap()), expected);
                assert_eq!(bits(&a.evaluate_local(&ctx, Some(&mut bindings), None).unwrap()), expected);
                assert_eq!(bits(&b.try_evaluate(&ctx).unwrap()), expected);
            }
        }
    }

    #[test]
    fn shared_cases_preserve_order_and_nested_colors() {
        let stop = |a: &str, b: &str, c: &str| {
            json!([
                "match",
                ["get", "kind"],
                "road",
                ["case", ["all", ["has", "x"], ["==", ["get", "x"], 1]], a, ["has", "x"], b, c],
                "black"
            ])
        };
        let curve = json!([
            "interpolate-lab",
            ["linear"],
            ["zoom"],
            2,
            "white",
            5,
            stop("red", "blue", "green"),
            9,
            stop("#1234", "yellow", "purple")
        ]);
        let e = compile_expression(&curve, &json!({"type":"color"}), None).unwrap();
        let mut scan = e.scan();
        for z in [1., 3.5, 5., 7., 9., 10., 3.5] {
            let prepared = e.prepare_zoom(z);
            assert!(prepared.palette.is_some());
            for props in [json!({}), json!({"kind":"road"}), json!({"kind":"road","x":1}), json!({"kind":"road","x":2})]
            {
                let f = feature(props);
                let mut ctx = EvalContext::new(&f);
                ctx.environment.globals.zoom = z;
                let expected = bits(&e.expr.evaluate(&ctx).unwrap());
                assert_eq!(bits(&scan.evaluate(&ctx)), expected);
                assert_eq!(bits(&prepared.evaluate(&ctx)), expected);
            }
        }
    }

    #[test]
    fn asymmetric_total_cases_and_prefix_cases_match_tree_while_mismatched_guards_bail() {
        let first = json!(["case", ["has", "x"], "red", ["has", "y"], "blue", "green"]);
        for other in [
            json!(["case", ["has", "y"], "red", ["has", "x"], "blue", "green"]),
            json!(["case", ["has", "x"], "red", ["has", "z"], "blue", "green"]),
            json!(["case", ["has", "x"], "red", "green"]),
            json!(["match", ["get", "x"], 1, "red", "green"]),
        ] {
            let curve = json!(["interpolate", ["linear"], ["zoom"], 0, first, 8, other]);
            let e = compile_expression(&curve, &json!({"type":"color"}), None).unwrap();
            let vm = e.compiled.as_ref().expect("expected compiled asymmetric color ramp");
            for z in [0., 4., 8.] {
                for data in [json!({}), json!({"x": 1}), json!({"y": 1}), json!({"x": 1, "y": 1, "z": 1})] {
                    let f = feature(data);
                    let mut ctx = EvalContext::at_zoom(z).with_feature(&f);
                    let expected = bits(&e.expr.evaluate(&ctx).unwrap());
                    assert_eq!(bits(&vm.eval(&ctx).unwrap()), expected);
                    ctx.environment.globals.zoom = z;
                    assert_eq!(bits(&e.prepare_zoom(z).evaluate(&ctx)), expected);
                }
            }
        }
        // Guard-equivalent thresholds compile and preserve error boundaries.
        let guarded = json!([
            "interpolate",
            ["linear"],
            ["zoom"],
            10,
            ["case", ["all", ["==", ["get", "a"], true], [">", ["get", "n"], 5]], "red", "blue"],
            14,
            ["case", ["all", ["==", ["get", "a"], true], [">", ["get", "n"], 10]], "green", "yellow"]
        ]);
        let e = compile_expression(&guarded, &json!({"type":"color"}), None).unwrap();
        assert!(e.compiled.is_some());
        for z in [8., 10., 12., 14., 16.] {
            for data in [
                json!({"a": true, "n": 3}),
                json!({"a": true, "n": 7}),
                json!({"a": true, "n": 15}),
                json!({"a": false, "n": "bad"}),
            ] {
                let f = feature(data);
                let ctx = EvalContext::at_zoom(z).with_feature(&f);
                assert_eq!(bits(&e.try_evaluate(&ctx).unwrap()), bits(&e.expr.evaluate(&ctx).unwrap()));
            }
            let bad = feature(json!({"a": true, "n": "bad"}));
            let ctx = EvalContext::at_zoom(z).with_feature(&bad);
            assert_eq!(e.try_evaluate(&ctx).unwrap_err(), e.expr.evaluate(&ctx).unwrap_err());
        }
        // Mismatched guards across stops must stay on the tree so a stop cannot error out of zoom range.
        for bad_curve in [
            json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                0,
                ["case", [">", ["get", "x"], 1], "red", "blue"],
                8,
                ["case", [">", ["get", "y"], 1], "green", "yellow"]
            ]),
            json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                0,
                ["case", ["has", "x"], "red", [">", ["get", "y"], 1], "blue", "green"],
                8,
                ["case", ["has", "x"], "white", "black"]
            ]),
            json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                0,
                "red",
                8,
                ["case", [">", ["get", "x"], 1], "blue", "green"]
            ]),
        ] {
            let e = compile_expression(&bad_curve, &json!({"type":"color"}), None).unwrap();
            assert!(e.compiled.is_none());
            assert!(e.prepare_zoom(2.).program.is_none());
        }
    }

    #[test]
    fn different_selectors_compile_and_nonliteral_colors_stay_on_the_tree() {
        let key = json!(["coalesce", ["get", "x"], 1]);
        let first = json!(["match", key, 1, "red", 2, "green", "black"]);
        for other in [
            json!(["match", ["coalesce", ["get", "y"], 1], 1, "red", 2, "green", "black"]),
            json!(["match", ["coalesce", ["get", "x"], 2], 1, "red", 2, "green", "black"]),
            json!(["match", key, 2, "red", 1, "green", "black"]),
            json!(["match", key, 2, "green", "black"]),
        ] {
            let curve = json!(["interpolate", ["linear"], ["zoom"], 0, first, 8, other]);
            let e = compile_expression(&curve, &json!({"type":"color"}), None).unwrap();
            let vm = e.compiled.as_ref().expect("expected compiled asymmetric match ramp");
            for z in [0., 4., 8.] {
                for data in [json!({}), json!({"x": 1}), json!({"x": 2, "y": 2}), json!({"x": 3, "y": 1})] {
                    let f = feature(data);
                    let ctx = EvalContext::at_zoom(z).with_feature(&f);
                    assert_eq!(bits(&vm.eval(&ctx).unwrap()), bits(&e.expr.evaluate(&ctx).unwrap()));
                }
            }
        }
        let non_lit = json!([
            "interpolate",
            ["linear"],
            ["zoom"],
            0,
            first,
            8,
            ["match", key, 1, "red", 2, ["get", "color"], "black"]
        ]);
        let e = compile_expression(&non_lit, &json!({"type":"color"}), None).unwrap();
        assert!(e.compiled.is_none());
        assert!(e.prepare_zoom(2.).program.is_none());
    }

    #[test]
    fn deep_nested_color_trees_and_alpha_let_wrappers() {
        let wrap_alpha = |inner: serde_json::Value, alpha: serde_json::Value| {
            json!([
                "let",
                "c",
                ["to-rgba", inner],
                ["rgba", ["at", 0, ["var", "c"]], ["at", 1, ["var", "c"]], ["at", 2, ["var", "c"]], alpha]
            ])
        };
        let deep = |leaf1: &str, leaf2: &str| {
            json!([
                "case",
                ["==", ["get", "t"], "dark"],
                [
                    "match",
                    ["get", "k1"],
                    "a",
                    [
                        "match",
                        ["get", "k2"],
                        "b",
                        ["match", ["get", "k3"], "c", ["case", ["has", "flag"], leaf1, leaf2], "navy"],
                        "teal"
                    ],
                    "gray"
                ],
                "white"
            ])
        };
        let scale_case = json!(["*", ["at", 3, ["var", "c"]], ["case", ["==", ["get", "dim"], true], 0.5, 1.0]]);
        let scale_const = json!(["*", ["at", 3, ["var", "c"]], 0.25]);
        let set_const = json!(0.6);

        let exprs = [
            // Depth-5 tree with constant Set and Scale alpha inside interpolate.
            json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                4,
                wrap_alpha(deep("rgba(200, 100, 50, 0.8)", "red"), set_const),
                12,
                wrap_alpha(deep("rgba(50, 150, 250, 0.8)", "blue"), scale_const.clone())
            ]),
            // Dynamic ScaleCase mixed with constant Scale inside interpolate.
            json!([
                "interpolate",
                ["linear"],
                ["zoom"],
                4,
                wrap_alpha(deep("rgba(200, 100, 50, 0.8)", "red"), scale_const.clone()),
                10,
                wrap_alpha(deep("rgba(50, 150, 250, 0.8)", "blue"), scale_case.clone()),
                16,
                wrap_alpha(deep("rgba(10, 20, 30, 0.4)", "green"), scale_const)
            ]),
            // Standalone dynamic alpha let (uses alpha_color).
            wrap_alpha(deep("rgba(120, 80, 40, 0.8)", "yellow"), scale_case),
        ];
        let samples = [
            json!({"t": "dark", "k1": "a", "k2": "b", "k3": "c", "flag": 1, "dim": true}),
            json!({"t": "dark", "k1": "a", "k2": "b", "k3": "c", "dim": false}),
            json!({"t": "dark", "k1": "a", "k2": "other", "dim": true}),
            json!({"t": "light", "dim": true}),
            json!({}),
        ];
        for expr_json in &exprs {
            let e = compile_expression(expr_json, &json!({"type": "color"}), None).unwrap();
            let vm = e.compiled.as_ref().expect("expected compiled color program");
            let mut scan = e.scan();
            for z in [2., 4., 7., 10., 13., 16., 18.] {
                let prepared = e.prepare_zoom(z);
                for data in &samples {
                    let f = feature(data.clone());
                    let mut ctx = EvalContext::new(&f);
                    ctx.environment.globals.zoom = z;
                    let expected = bits(&e.expr.evaluate(&ctx).unwrap());
                    assert_eq!(bits(&vm.eval(&ctx).unwrap()), expected, "z={z} {data}");
                    assert_eq!(bits(&scan.evaluate(&ctx)), expected, "z={z} {data}");
                    assert_eq!(bits(&prepared.try_evaluate(&ctx).unwrap()), expected, "z={z} {data}");
                }
            }
        }
        // Out-of-range alpha scale must fall back to the tree evaluator instead of clamping.
        let overflow = wrap_alpha(
            json!(["match", ["get", "k"], "a", "rgba(255, 0, 0, 0.8)", "blue"]),
            json!(["*", ["at", 3, ["var", "c"]], 2.0]),
        );
        let e = compile_expression(&overflow, &json!({"type": "color"}), None).unwrap();
        assert!(e.compiled.is_none());
        // Mismatched ScaleCase conditions across stops must fall back to the tree evaluator.
        let mismatch = json!([
            "interpolate",
            ["linear"],
            ["zoom"],
            4,
            wrap_alpha(
                json!(["match", ["get", "k"], "a", "red", "blue"]),
                json!(["*", ["at", 3, ["var", "c"]], ["case", ["has", "x"], 0.5, 1.0]])
            ),
            12,
            wrap_alpha(
                json!(["match", ["get", "k"], "a", "green", "black"]),
                json!(["*", ["at", 3, ["var", "c"]], ["case", ["has", "y"], 0.5, 1.0]])
            )
        ]);
        let e = compile_expression(&mismatch, &json!({"type": "color"}), None).unwrap();
        assert!(e.compiled.is_none());
    }
}
