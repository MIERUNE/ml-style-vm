//! A zoom curve whose nonconstant stops select colors with the same branches.
//! The VM selects an arm once. At a fixed zoom it selects a precomputed color.
use super::{Bin, Boolean, Cases, Choice, Expr, Lowering, MAX_STRING_IDS, Node, NodeId, Value, literal};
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

// An index beyond the last output selects the fallback. A literal stop
// contributes the same color to every path, including nested branches.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Path {
    color: [u8; 6],
    alpha: u8,
}

fn arm(stop: &Expr, index: usize) -> &Expr {
    match &stop.node {
        Node::Match { outputs, otherwise, .. } => outputs.get(index).unwrap_or(otherwise),
        Node::Case { branches, otherwise } => branches.get(index).map_or(otherwise, |(_, value)| value),
        _ => stop,
    }
}

impl Path {
    fn at(self, mut stop: &Expr) -> &Expr {
        for i in self.color {
            stop = arm(stop, i as usize);
        }
        stop
    }
}

#[derive(Debug)]
pub(super) enum Ramp {
    Position(Arc<InterpolateNode>),
    Matched(Arc<InterpolateNode>, Box<[Path]>),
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
        let Ramp::Matched(_, paths) = ramp else { return ramp.sample(z, x).map(Arc::new) };
        let index = x as usize;
        if let Some(Some((zoom, color))) = self.0.get(index)
            && *zoom == z.to_bits()
        {
            return Some(color.clone());
        }
        let color = ramp.sample(z, x)?;
        if self.0.is_empty() {
            self.0.resize(paths.len(), None);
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
            Self::Matched(n, paths) => Interval::new(n, z)?.sample(n, *paths.get(x as usize)?),
        }
    }

    pub(super) fn palette(&self, z: f64) -> Option<Arc<[Arc<Color>]>> {
        let Self::Matched(n, paths) = self else { return None };
        let interval = Interval::new(n, z)?;
        paths.iter().map(|&path| interval.sample(n, path).map(Arc::new)).collect()
    }
}

struct Interval<'a> {
    lower: &'a Expr,
    upper: Option<(&'a Expr, f64)>,
}

impl<'a> Interval<'a> {
    fn new(n: &'a InterpolateNode, z: f64) -> Option<Self> {
        if z.is_nan() {
            return None;
        }
        if z <= *n.labels.first()? {
            return Some(Self { lower: n.outputs.first()?, upper: None });
        }
        if z >= *n.labels.last()? {
            return Some(Self { lower: n.outputs.last()?, upper: None });
        }
        let i = n.labels.partition_point(|&label| label <= z).checked_sub(1)?;
        Some(Self { lower: &n.outputs[i], upper: Some((&n.outputs[i + 1], n.factor(z, i))) })
    }

    fn sample(&self, n: &InterpolateNode, path: Path) -> Option<Color> {
        let eval = |stop: &Expr| {
            let (base, alpha) = unwrap_alpha_let(stop);
            alpha.apply_at(color(path.at(base))?, path.alpha as usize)
        };
        let a = eval(self.lower)?;
        let Some((upper, t)) = self.upper else { return Some(a) };
        Some(Color::interpolate(&a, &eval(upper)?, t, n.space))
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
        let mut paths = Vec::new();
        let color_ir = self.color_branch(&bases, Path::default(), 0, &mut |lower, path| {
            let slot = (paths.len() / n_alphas) as f64;
            for a in 0..n_alphas {
                let mut p = path;
                p.alpha = a as u8;
                for &(base, alpha) in &unwrapped {
                    alpha.apply_at(color(p.at(base))?, a)?;
                }
                paths.push(p);
            }
            Some(lower.arena.lit(slot))
        })?;
        let ir = match alpha_sel {
            Some((alpha_ir, n_a)) => {
                self.arena.bin(Bin::Add, self.arena.bin(Bin::Mul, color_ir, self.arena.lit(n_a as f64)), alpha_ir)
            }
            None => color_ir,
        };
        Some((ir, Ramp::Matched(n.clone(), paths.into_boxed_slice())))
    }

    fn color_choices(
        &mut self,
        bases: &[&Expr],
        mods: &[AlphaMod<'_>],
        sample: &mut dyn FnMut(Path) -> Option<Color>,
    ) -> Option<NodeId> {
        let alpha_sel = self.alpha_selector(mods)?;
        let Some((alpha_ir, n_alphas)) = alpha_sel else {
            return self.color_branch(bases, Path::default(), 0, &mut |lower, path| {
                lower.constant(Choice, &Value::color(sample(path)?))
            });
        };
        let mut table = Vec::new();
        let color_ir = self.color_branch(bases, Path::default(), 0, &mut |lower, path| {
            let slot = (table.len() / n_alphas) as f64;
            for a in 0..n_alphas {
                let mut p = path;
                p.alpha = a as u8;
                table.push(Value::color(sample(p)?));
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
        self.color_choices(&bases, &mods, &mut |path| interval.sample(n, path))
    }

    pub(super) fn alpha_color(&mut self, e: &Expr) -> Option<NodeId> {
        let (base, alpha) = unwrap_alpha_let(e);
        if matches!(alpha, AlphaMod::Keep) {
            return None;
        }
        self.color_choices(&[base], &[alpha], &mut |path| alpha.apply_at(color(path.at(base))?, path.alpha as usize))
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn color_branch(
        &mut self,
        stops: &[&Expr],
        path: Path,
        depth: usize,
        result: &mut dyn FnMut(&mut Self, Path) -> Option<NodeId>,
    ) -> Option<NodeId> {
        // A missing arm can reuse an entire nested fallback. Charge each
        // expansion to the same budget as ordinary expression lowering.
        self.inputs.count_node()?;
        let dynamic = stops.iter().copied().filter(|s| color(s).is_none());
        let Some(full) = dynamic.clone().max_by_key(|s| match &s.node {
            Node::Match { cases, .. } => cases.len(),
            _ => 0,
        }) else {
            return result(self, path);
        };
        if depth == path.color.len() {
            return None;
        }
        enum Selector<'a> {
            Match((NodeId, NodeId), &'a Cases),
            Case(Vec<NodeId>),
        }
        let (selector, count) = match &full.node {
            Node::Match { input, cases, outputs, .. } if cases.len() <= MAX_STRING_IDS && outputs.len() <= 64 => {
                let selector = self.match_input(input, cases)?;
                for stop in dynamic {
                    if core::ptr::eq(stop, full) {
                        continue;
                    }
                    let Node::Match { input, cases: labels, outputs: arms, .. } = &stop.node else { return None };
                    if !compatible(cases, labels, arms.len()) {
                        return None;
                    }
                    // Compare coalesce defaults against the full dispatch table.
                    let (tag, value) = self.match_input(input, cases)?;
                    if !self.arena.same(selector.0, tag) || !self.arena.same(selector.1, value) {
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
                // Keep first-match semantics. Even a reordered test can change
                // which color is chosen or whether a guard fails.
                for stop in dynamic {
                    if core::ptr::eq(stop, full) {
                        continue;
                    }
                    let Node::Case { branches, .. } = &stop.node else { return None };
                    if branches.len() != tests.len() {
                        return None;
                    }
                    for (j, (expected, (test, _))) in tests.iter().zip(branches).enumerate() {
                        let actual = if j == 0 && depth == 0 {
                            self.lower(test, Boolean)?
                        } else {
                            self.lower_conditional(test, Boolean)?
                        };
                        if !self.arena.same(*expected, actual) {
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
            let mut child = path;
            child.color[depth] = i as u8;
            children.clear();
            children.extend(stops.iter().map(|s| arm(s, i)));
            branches.push(self.color_branch(&children, child, depth + 1, result)?);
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
    fn cases_require_the_same_ordered_tests() {
        let first = json!(["case", ["has", "x"], "red", ["has", "y"], "blue", "green"]);
        for other in [
            json!(["case", ["has", "y"], "red", ["has", "x"], "blue", "green"]),
            json!(["case", ["has", "x"], "red", ["has", "z"], "blue", "green"]),
            json!(["case", ["has", "x"], "red", "green"]),
            json!(["match", ["get", "x"], 1, "red", "green"]),
        ] {
            let curve = json!(["interpolate", ["linear"], ["zoom"], 0, first, 8, other]);
            let e = compile_expression(&curve, &json!({"type":"color"}), None).unwrap();
            assert!(e.compiled.is_none());
            assert!(e.prepare_zoom(2.).program.is_none());
        }
    }

    #[test]
    fn different_selectors_or_nonliteral_colors_stay_on_the_tree() {
        let key = json!(["coalesce", ["get", "x"], 1]);
        let first = json!(["match", key, 1, "red", 2, "green", "black"]);
        for other in [
            json!(["match", ["coalesce", ["get", "y"], 1], 1, "red", 2, "green", "black"]),
            json!(["match", ["coalesce", ["get", "x"], 2], 1, "red", 2, "green", "black"]),
            json!(["match", key, 2, "red", 1, "green", "black"]),
            json!(["match", key, 2, "green", "black"]),
            json!(["match", key, 1, "red", 2, ["get", "color"], "black"]),
        ] {
            let curve = json!(["interpolate", ["linear"], ["zoom"], 0, first, 8, other]);
            let e = compile_expression(&curve, &json!({"type":"color"}), None).unwrap();
            assert!(e.compiled.is_none());
            assert!(e.prepare_zoom(2.).program.is_none());
        }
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

#[cfg(feature = "archive")]
record!(Path { color, alpha });

#[cfg(feature = "archive")]
variants!(Ramp {
    0 => Position(a),
    1 => Matched(a, b),
});
