//! A zoom curve whose nonconstant stops select colors with the same branches.
//! The VM selects an arm once. At a fixed zoom it selects a precomputed color.
use super::{Boolean, Cases, Choice, Expr, Lowering, Node, NodeId, Value, literal};
use crate::{color::Color, expr::InterpolateNode};
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

fn color(expr: &Expr) -> Option<Color> {
    let Value::Color(c) = literal(expr)? else { return None };
    Some(**c)
}

// An index beyond the last output selects the fallback. A literal stop
// contributes the same color to every path, including nested branches.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Path([u8; 2]);

fn arm(stop: &Expr, index: usize) -> &Expr {
    match &stop.node {
        Node::Match { outputs, otherwise, .. } => outputs.get(index).unwrap_or(otherwise),
        Node::Case { branches, otherwise } => branches.get(index).map_or(otherwise, |(_, value)| value),
        _ => stop,
    }
}

impl Path {
    fn at(self, mut stop: &Expr) -> &Expr {
        for i in self.0 {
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
        let a = color(path.at(self.lower))?;
        let Some((upper, t)) = self.upper else { return Some(a) };
        Some(Color::interpolate(&a, &color(path.at(upper))?, t, n.space))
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
    pub(super) fn color_ramp(&mut self, n: &Arc<InterpolateNode>) -> Option<(NodeId, Ramp)> {
        if n.labels.len() > 1 && n.color_ramp().is_some() {
            return Some((self.lower(&n.input, super::Number)?, Ramp::Position(n.clone())));
        }
        let mut paths = Vec::new();
        let ir = self.select_colors(n, &mut |lower, path| {
            paths.push(path);
            Some(lower.arena.lit((paths.len() - 1) as f64))
        })?;
        Some((ir, Ramp::Matched(n.clone(), paths.into_boxed_slice())))
    }

    pub(super) fn color_match(&mut self, n: &InterpolateNode, zoom: f64) -> Option<NodeId> {
        let interval = Interval::new(n, zoom)?;
        self.select_colors(n, &mut |lower, path| lower.constant(Choice, &Value::color(interval.sample(n, path)?)))
    }

    fn select_colors(
        &mut self,
        n: &InterpolateNode,
        result: &mut impl FnMut(&mut Self, Path) -> Option<NodeId>,
    ) -> Option<NodeId> {
        if n.input.compound_name() != Some("zoom") || !(2..=32).contains(&n.labels.len()) {
            return None;
        }
        let stops = n.outputs.iter().collect::<Vec<_>>();
        self.color_branch(&stops, Path::default(), 0, result)
    }

    fn color_branch(
        &mut self,
        stops: &[&Expr],
        path: Path,
        depth: usize,
        result: &mut impl FnMut(&mut Self, Path) -> Option<NodeId>,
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
        if depth == path.0.len() {
            return None;
        }
        enum Selector<'a> {
            Match((NodeId, NodeId), &'a Cases),
            Case(Vec<NodeId>),
        }
        let (selector, count) = match &full.node {
            Node::Match { input, cases, outputs, .. } if cases.len() <= 64 => {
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
                let tests = branches.iter().map(|(test, _)| self.lower(test, Boolean)).collect::<Option<Vec<_>>>()?;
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
                    for (expected, (test, _)) in tests.iter().zip(branches) {
                        let actual = self.lower(test, Boolean)?;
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
            child.0[depth] = i as u8;
            children.clear();
            children.extend(stops.iter().map(|s| arm(s, i)));
            branches.push(self.color_branch(&children, child, depth + 1, result)?);
        }
        let fallback = branches.pop()?;
        Some(match selector {
            Selector::Match(input, cases) => self.select_match(input, cases, &branches, fallback),
            Selector::Case(tests) => tests
                .into_iter()
                .zip(branches)
                .rev()
                .fold(fallback, |rest, (test, value)| self.arena.branch(test, value, rest)),
        })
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
                    let mut ctx = EvalContext { feature: Some(&f), ..Default::default() };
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
                let mut ctx = EvalContext { feature: Some(&f), ..Default::default() };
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
                let mut ctx = EvalContext { feature: Some(&f), ..Default::default() };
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
}

#[cfg(feature = "archive")]
wrapper!(Path);

#[cfg(feature = "archive")]
variants!(Ramp {
    0 => Position(a),
    1 => Matched(a, b),
});
