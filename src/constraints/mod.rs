//! Necessary conditions for a filter to return true. Unknown subtrees impose no
//! conditions, including under negation. Never complement an approximation.

use alloc::borrow::ToOwned;
use alloc::string::String;
use alloc::vec::Vec;
mod property;
use crate::{
    Expr, Expression, Node, Object, Type, Value,
    expr::{Cases, CmpOp},
    style::Layer,
};
use alloc::collections::BTreeMap;
use core::ops::Range;
use property::Bounds;

// Bound the cost of long disjunctions and large literal lists. Widen only
// the affected dimension when its representation grows too large.
const MAX_VALUES: usize = 256;
const MAX_RANGES: usize = 64;
const MAX_VISITS: usize = 4096;

#[derive(Clone, Debug)]
enum Zooms {
    Empty,
    Single(Range<f64>),
    Many(Vec<Range<f64>>),
}

// A comparison gives one half-open interval, or two for !=. Clip to the
// caller's domain before discarding empty intervals.
fn zoom_ranges(op: CmpOp, n: f64, domain: &Range<f64>) -> (Range<f64>, Option<Range<f64>>) {
    let (lo, hi) = (n.max(domain.start), n.next_up().min(domain.end));
    match op {
        CmpOp::Eq => (lo..hi, None),
        CmpOp::Ne => (domain.start..n.min(domain.end), Some(n.next_up().max(domain.start)..domain.end)),
        CmpOp::Lt => (domain.start..n.min(domain.end), None),
        CmpOp::Le => (domain.start..hi, None),
        CmpOp::Gt => (n.next_up().max(domain.start)..domain.end, None),
        CmpOp::Ge => (lo..domain.end, None),
    }
}

impl Zooms {
    fn from_range(r: &Range<f64>) -> Self {
        if r.start < r.end { Self::Single(r.clone()) } else { Self::Empty }
    }

    fn from_pair(a: Range<f64>, b: Range<f64>) -> Self {
        match (!a.is_empty(), !b.is_empty()) {
            (false, false) => Self::Empty,
            (true, false) => Self::Single(a),
            (false, true) => Self::Single(b),
            (true, true) => Self::Many(vec![a, b]),
        }
    }

    fn as_slice(&self) -> &[Range<f64>] {
        match self {
            Self::Empty => &[],
            Self::Single(r) => core::slice::from_ref(r),
            Self::Many(v) => v.as_slice(),
        }
    }

    fn is_empty(&self) -> bool {
        matches!(self, Self::Empty)
    }

    fn clear(&mut self) {
        *self = Self::Empty;
    }

    fn intersect_with(&mut self, other: &Self) {
        match (&*self, other) {
            (Self::Empty, _) | (_, Self::Empty) => {
                *self = Self::Empty;
                return;
            }
            (Self::Single(a), Self::Single(b)) => {
                let start = a.start.max(b.start);
                let end = a.end.min(b.end);
                *self = if start < end { Self::Single(start..end) } else { Self::Empty };
                return;
            }
            _ => {}
        }
        let mut overlap = Vec::new();
        let mut right = other.as_slice().iter().peekable();
        for a in self.as_slice() {
            while let Some(b) = right.peek() {
                if b.start >= a.end {
                    break;
                }
                if b.end > a.start {
                    overlap.push(a.start.max(b.start)..a.end.min(b.end));
                }
                if b.end > a.end {
                    break;
                }
                right.next();
            }
        }
        if overlap.len() <= MAX_RANGES {
            *self = match overlap.len() {
                0 => Self::Empty,
                1 => Self::Single(overlap.pop().unwrap()),
                _ => Self::Many(overlap),
            };
        }
    }

    fn union_with(&mut self, other: Self, domain: &Range<f64>) {
        match (&*self, &other) {
            (_, Self::Empty) => return,
            (Self::Empty, _) => {
                *self = other;
                return;
            }
            (Self::Single(a), Self::Single(b)) if a.start <= b.end && b.start <= a.end => {
                *self = Self::Single(a.start.min(b.start)..a.end.max(b.end));
                return;
            }
            _ => {}
        }
        let (left, right) = (self.as_slice(), other.as_slice());
        let mut merged: Vec<Range<f64>> = Vec::with_capacity(left.len() + right.len());
        let (mut i, mut j) = (0, 0);
        while i < left.len() || j < right.len() {
            let next = if j == right.len() || (i < left.len() && left[i].start.total_cmp(&right[j].start).is_le()) {
                let r = left[i].clone();
                i += 1;
                r
            } else {
                let r = right[j].clone();
                j += 1;
                r
            };
            if let Some(last) = merged.last_mut()
                && next.start <= last.end
            {
                last.end = last.end.max(next.end);
            } else {
                merged.push(next);
            }
        }
        *self = if merged.len() > MAX_RANGES {
            Self::from_range(domain)
        } else if merged.len() == 1 {
            Self::Single(merged.pop().unwrap())
        } else {
            Self::Many(merged)
        };
    }
}

/// Conservative, independent projections of successful filter evaluations.
/// An empty zoom list proves that the filter cannot match. A nonempty list
/// does not guarantee a match. Correlations between keys and zooms can be lost.
#[derive(Clone, Debug)]
pub struct FilterConstraints {
    zooms: Zooms,
    values: BTreeMap<String, Vec<Value>>,
    bounds: BTreeMap<String, Bounds>,
}

impl FilterConstraints {
    /// Sorted, disjoint, half-open ranges of finite filter zooms.
    /// Inclusive upper bounds use the next representable float.
    pub fn zoom_ranges(&self) -> &[Range<f64>] {
        self.zooms.as_slice()
    }

    /// True only if no feature can match anywhere in the requested interval.
    pub fn is_impossible(&self) -> bool {
        self.zooms.is_empty()
    }

    /// Possible values of a feature property on a match, or `None` if unbounded
    /// or unknown. Null includes a missing key. Compare with [`Value::strict_eq`].
    pub fn property_values(&self, key: &str) -> Option<&[Value]> {
        self.values.get(key).map(Vec::as_slice)
    }

    /// Finite sets of allowed property values. Absent keys may be unrestricted.
    pub fn finite_properties(&self) -> impl Iterator<Item = (&str, &[Value])> {
        self.values.iter().map(|(key, values)| (key.as_str(), values.as_slice()))
    }

    pub(crate) fn unrestricted(zooms: &Range<f64>) -> Self {
        Self { zooms: Zooms::from_range(zooms), values: BTreeMap::new(), bounds: BTreeMap::new() }
    }

    fn restrict(mut self, key: &str, values: &[Value]) -> Self {
        if values.len() > MAX_VALUES {
            return self;
        }
        let mut allowed = Vec::new();
        for value in values {
            if !matches!(value, Value::Null | Value::String(_) | Value::Bool(_) | Value::Number(_)) {
                return self;
            }
            if !allowed.iter().any(|v: &Value| v.strict_eq(value)) {
                allowed.push(value.clone());
            }
        }
        if allowed.is_empty() {
            self.zooms.clear();
        } else {
            self.values.insert(key.to_owned(), allowed);
        }
        self
    }

    fn intersect(&mut self, other: Self) {
        self.zooms.intersect_with(&other.zooms);
        if self.is_impossible() {
            return;
        }
        for (key, mut allowed) in other.values {
            if let Some(bounds) = self.bounds.get(&key) {
                bounds.narrow(&mut allowed);
                if allowed.is_empty() {
                    self.zooms.clear();
                    return;
                }
            }
            if let Some(existing) = self.values.get_mut(&key) {
                existing.retain(|a| allowed.iter().any(|b| a.strict_eq(b)));
                if existing.is_empty() {
                    self.zooms.clear();
                    return;
                }
            } else {
                self.values.insert(key, allowed);
            }
        }
        for (key, bounds) in other.bounds {
            if let Some(values) = self.values.get_mut(&key) {
                bounds.narrow(values);
                if values.is_empty() {
                    self.zooms.clear();
                    return;
                }
            }
            if !self.bounds.entry(key).or_default().intersect(bounds) {
                self.zooms.clear();
                return;
            }
        }
    }

    pub(crate) fn union(&mut self, other: Self, domain: &Range<f64>) {
        if other.is_impossible() {
            return;
        }
        if self.is_impossible() {
            *self = other;
            return;
        }
        self.zooms.union_with(other.zooms, domain);
        self.bounds.retain(|key, bounds| {
            let Some(more) = other.bounds.get(key) else { return false };
            bounds.union(more);
            true
        });
        self.values.retain(|key, allowed| {
            let Some(more) = other.values.get(key) else { return false };
            for v in more {
                if !allowed.iter().any(|a| a.strict_eq(v)) {
                    if allowed.len() == MAX_VALUES {
                        return false;
                    }
                    allowed.push(v.clone());
                }
            }
            true
        });
    }
}

impl Expression {
    /// Infer necessary conditions for this filter to return true over a half-open
    /// range of finite evaluation zooms. Non-boolean expressions and truthy
    /// error defaults are treated as unrestricted.
    ///
    /// ```
    /// use ml_style_vm::compile_filter;
    /// use serde_json::json;
    /// let f = compile_filter(&json!(["all", [">=", ["zoom"], 12], ["==", ["get","class"], "road"]]), None).unwrap();
    /// assert!(f.filter_constraints(0.0..12.0).is_impossible());
    /// let c = f.filter_constraints(10.0..16.0);
    /// assert_eq!(c.zoom_ranges().first(), Some(&(12.0..16.0)));
    /// assert_eq!(c.property_values("class").unwrap()[0].as_str(), Some("road"));
    /// ```
    pub fn filter_constraints(&self, zooms: Range<f64>) -> FilterConstraints {
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.constraint_analyses += 1);
        if self.expr.ty != Type::Boolean || self.default.is_truthy() {
            return FilterConstraints::unrestricted(&zooms);
        }
        let mut ctx = Analyzer { state: self.global_state.as_deref(), remaining: MAX_VISITS };
        analyze(&self.expr, &zooms, false, &mut ctx)
    }
}

impl Layer {
    /// Include the layer's minzoom and maxzoom when the display and filter zoom
    /// are the same. For different zooms, check the display range separately and
    /// call [`Expression::filter_constraints`] on the filter with its own range.
    /// Visibility and uncompiled inputs never provide extra restrictions.
    pub fn filter_constraints(&self, zooms: Range<f64>) -> FilterConstraints {
        let domain = self.data.min_zoom.max(zooms.start)..self.data.max_zoom.min(zooms.end);
        self.constraints_at_filter_zooms(domain)
    }

    // The caller has already checked display visibility.
    pub(crate) fn constraints_at_filter_zooms(&self, domain: Range<f64>) -> FilterConstraints {
        if !self.data.has_uncompiled_inputs
            && let Some(f) = &self.data.filter
        {
            f.filter_constraints(domain)
        } else {
            FilterConstraints::unrestricted(&domain)
        }
    }
}

// A single assertion passes its input through or fails the filter. Coercions
// and multi-argument assertions can change the value, so keep them opaque.
fn operand(mut e: &Expr) -> &Expr {
    for _ in 0..64 {
        match &e.node {
            Node::Let { result, .. } => e = result,
            Node::Var { bound, .. } => e = bound,
            Node::Assertion { args, .. } if args.len() == 1 => e = &args[0],
            _ => break,
        }
    }
    e
}

fn get_key(e: &Expr) -> Option<&str> {
    let Node::Compound { name, args, .. } = &operand(e).node else {
        return None;
    };
    let [key] = args.as_ref() else {
        return None;
    };
    let Node::Literal(Value::String(key)) = &key.node else {
        return None;
    };
    (*name == "get").then_some(key)
}

struct Analyzer<'a> {
    state: Option<&'a Object>,
    // Bound repeated visits to shared bindings and nested case conditions.
    remaining: usize,
}

impl Analyzer<'_> {
    fn fixed<'a>(&'a self, e: &'a Expr) -> Option<&'a Value> {
        match &operand(e).node {
            Node::Literal(value) => Some(value),
            Node::GlobalState(key) => Some(self.state?.get(key.as_str()).unwrap_or(&Value::Null)),
            _ => None,
        }
    }
}

fn analyze(e: &Expr, domain: &Range<f64>, negated: bool, ctx: &mut Analyzer<'_>) -> FilterConstraints {
    use CmpOp::*;
    let mut result = FilterConstraints::unrestricted(domain);
    if result.is_impossible() || ctx.remaining == 0 {
        return result;
    }
    ctx.remaining -= 1;
    let e = operand(e);
    if let Some(Value::Bool(b)) = ctx.fixed(e) {
        if *b == negated {
            result.zooms.clear();
        }
        return result;
    }
    match &e.node {
        Node::Compound { name, args, .. } => match (*name, args.as_ref()) {
            ("!", [child]) => return analyze(child, domain, !negated, ctx),
            ("all" | "any", _) => {
                let union = (*name == "any") != negated;
                if union {
                    result.zooms.clear();
                }
                for child in args {
                    let part = analyze(child, domain, negated, ctx);
                    if union {
                        result.union(part, domain);
                    } else {
                        result.intersect(part);
                        if result.is_impossible() {
                            break;
                        }
                    }
                }
            }
            ("has" | "filter-has", [key]) => {
                if let Node::Literal(Value::String(k)) = &key.node {
                    return result.presence(k, !negated);
                }
            }
            // Legacy operators read literal slots directly, without evaluating them.
            (op, [key, values]) if op.starts_with("filter-") => {
                if let (Node::Literal(Value::String(k)), Node::Literal(v)) = (&key.node, &values.node) {
                    let op = match op {
                        "filter-==" => Eq,
                        "filter-<" => Lt,
                        "filter-<=" => Le,
                        "filter->" => Gt,
                        "filter->=" => Ge,
                        "filter-in-small" | "filter-in-large" => {
                            if let Value::Array(items) = v {
                                return result.membership(k, items, negated);
                            }
                            return result;
                        }
                        _ => return result,
                    };
                    return result.compare(k, op, v, negated);
                }
            }
            _ => {}
        },
        Node::In { needle, haystack, .. } => {
            if let (Some(key), Some(Value::Array(items))) = (get_key(needle), ctx.fixed(haystack)) {
                return result.membership(key, items, negated);
            }
        }
        Node::Comparison { op, lhs, rhs, collator: None, .. } => {
            let (input, value, op) = match (ctx.fixed(lhs), ctx.fixed(rhs)) {
                (_, Some(v)) => (operand(lhs), v, *op),
                (Some(v), _) => (
                    operand(rhs),
                    v,
                    match op {
                        Lt => Gt,
                        Le => Ge,
                        Gt => Lt,
                        Ge => Le,
                        _ => *op,
                    },
                ),
                _ => return result,
            };
            if let Some(key) = get_key(input) {
                return result.compare(key, op, value, negated);
            }
            let op = if negated {
                match op {
                    Eq => Ne,
                    Ne => Eq,
                    Lt => Ge,
                    Le => Gt,
                    Gt => Le,
                    Ge => Lt,
                }
            } else {
                op
            };
            if let (Some("zoom"), Value::Number(n)) = (input.compound_name(), value)
                && n.is_finite()
            {
                let (first, second) = zoom_ranges(op, *n, domain);
                result.zooms = match second {
                    Some(second) => Zooms::from_pair(first, second),
                    None => Zooms::from_range(&first),
                };
            }
        }
        Node::Step { input, labels, outputs, .. } if operand(input).compound_name() == Some("zoom") => {
            result.zooms.clear();
            for (i, output) in outputs.iter().enumerate() {
                let end = labels.get(i + 1).copied().unwrap_or(f64::INFINITY);
                let interval = domain.start.max(labels[i])..domain.end.min(end);
                if !interval.is_empty() {
                    result.union(analyze(output, &interval, negated, ctx), domain);
                }
            }
        }
        Node::Case { branches, otherwise } if branches.len() <= MAX_VALUES => {
            let mut pending = result.clone();
            result.zooms.clear();
            for (test, output) in branches {
                let mut part = analyze(test, domain, false, ctx);
                part.intersect(pending.clone());
                part.intersect(analyze(output, domain, negated, ctx));
                result.union(part, domain);
                pending.intersect(analyze(test, domain, true, ctx));
                if pending.is_impossible() {
                    return result;
                }
            }
            pending.intersect(analyze(otherwise, domain, negated, ctx));
            result.union(pending, domain);
        }
        Node::Match { input, cases, outputs, otherwise, .. } if cases.len() <= MAX_VALUES => {
            let Some(key) = get_key(input) else { return result };
            let mut labels = vec![Vec::new(); outputs.len()];
            match cases {
                Cases::Numbers(nums) => {
                    for &(n, i) in nums.iter() {
                        labels[i as usize].push(Value::Number(n));
                    }
                }
                Cases::Strings(strings) => {
                    for (s, i) in strings {
                        labels[*i as usize].push(Value::from(&**s));
                    }
                }
            }
            let all: Vec<_> = labels.iter().flatten().cloned().collect();
            result = result.membership(key, &all, true);
            result.intersect(analyze(otherwise, domain, negated, ctx));
            for (values, output) in labels.into_iter().zip(outputs) {
                let mut part = FilterConstraints::unrestricted(domain).restrict(key, &values);
                part.intersect(analyze(output, domain, negated, ctx));
                result.union(part, domain);
            }
        }
        _ => {}
    }
    result
}

#[cfg(kani)]
#[kani::proof]
fn zoom_bounds() {
    let n: f64 = kani::any();
    kani::assume(n.is_finite());
    let domain = kani::any::<f64>()..kani::any::<f64>();
    kani::assume(domain.start < domain.end);
    let x: f64 = kani::any();
    // Before clipping, +infinity is a possible input too.
    if !x.is_nan() {
        let up = n.next_up();
        assert_eq!(x <= n, x < up);
        assert_eq!(x > n, x >= up);
        assert_eq!(x == n, x >= n && x < up);
        assert_eq!(x != n, x < n || x >= up);
    }
    let op: CmpOp = kani::any();
    let expected = match op {
        CmpOp::Eq => x == n,
        CmpOp::Ne => x != n,
        CmpOp::Lt => x < n,
        CmpOp::Le => x <= n,
        CmpOp::Gt => x > n,
        CmpOp::Ge => x >= n,
    };
    let (first, second) = zoom_ranges(op, n, &domain);
    let actual = first.contains(&x) || second.is_some_and(|r| r.contains(&x));
    assert_eq!(actual, domain.contains(&x) && expected);
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::sync::Arc;
    use alloc::vec;
    use core::ops::RangeInclusive;

    const ZOOM_GRID: &[f64] = &[
        f64::NEG_INFINITY,
        -f64::MAX,
        -1.0,
        -5e-324,
        -0.0,
        0.0,
        5e-324,
        1.0_f64.next_down(),
        1.0,
        1.0_f64.next_up(),
        8.0_f64.next_down(),
        8.0,
        8.0_f64.next_up(),
        f64::MAX.next_down(),
        f64::MAX,
        f64::INFINITY,
    ];

    fn value_domain() -> Vec<Option<Value>> {
        vec![
            None,
            Some(Value::Null),
            Some(Value::Bool(false)),
            Some(Value::Bool(true)),
            Some(Value::Number(f64::NAN)),
            Some(Value::Number(f64::NEG_INFINITY)),
            Some(Value::Number(-f64::MAX)),
            Some(Value::Number(-1.0)),
            Some(Value::Number(-5e-324)),
            Some(Value::Number(-0.0)),
            Some(Value::Number(0.0)),
            Some(Value::Number(5e-324)),
            Some(Value::Number(1.0_f64.next_down())),
            Some(Value::Number(1.0)),
            Some(Value::Number(1.0_f64.next_up())),
            Some(Value::Number(f64::MAX)),
            Some(Value::Number(f64::INFINITY)),
            Some(Value::from("")),
            Some(Value::from("0")),
            Some(Value::from("1")),
            Some(Value::from("a")),
            Some(Value::Array(Arc::from([]))),
            Some(Value::Object(Arc::new(Default::default()))),
        ]
    }

    fn assert_zooms_invariants(zooms: &Zooms, label: &str) {
        let ranges = zooms.as_slice();
        assert!(ranges.len() <= MAX_RANGES, "{label}: exceeded MAX_RANGES ({})", ranges.len());
        for (i, r) in ranges.iter().enumerate() {
            assert!(r.start < r.end, "{label}: non-positive range {r:?}");
            if let Some(prev) = i.checked_sub(1).map(|j| &ranges[j]) {
                assert!(prev.end <= r.start, "{label}: unsorted or overlapping ranges {prev:?} and {r:?}");
            }
        }
    }

    fn zooms_contains(zooms: &Zooms, z: f64) -> bool {
        zooms.as_slice().iter().any(|r| r.contains(&z))
    }

    #[test]
    fn zooms_meet_and_join_are_sound_including_widening() {
        let domain = -f64::MAX..f64::INFINITY;
        let mut samples = vec![
            Zooms::Empty,
            Zooms::from_range(&(0.0..0.0)),
            Zooms::from_range(&(-0.0..5e-324)),
            Zooms::from_range(&(0.0..5e-324)),
            Zooms::from_range(&(0.0..8.0)),
            Zooms::from_range(&(8.0..8.0_f64.next_up())),
            Zooms::from_range(&(8.0_f64.next_up()..f64::INFINITY)),
            Zooms::from_range(&(f64::MAX..f64::INFINITY)),
            Zooms::from_pair(-1.0..0.0, 5e-324..8.0),
            Zooms::from_pair(-1.0..1.0, 1.0_f64.next_up()..8.0_f64.next_up()),
        ];

        // Two multi-range sets whose union exceeds MAX_RANGES (64) to exercise widening.
        let mut even = Zooms::Empty;
        let mut odd = Zooms::Empty;
        for i in 0..40 {
            let base = (i * 4) as f64;
            even.union_with(Zooms::from_range(&(base..base + 1.0)), &domain);
            odd.union_with(Zooms::from_range(&(base + 2.0..base + 3.0)), &domain);
        }
        samples.push(even);
        samples.push(odd);

        for (i, a) in samples.iter().enumerate() {
            assert_zooms_invariants(a, "sample");
            for (j, b) in samples.iter().enumerate() {
                let mut met = a.clone();
                met.intersect_with(b);
                assert_zooms_invariants(&met, "meet");
                for &z in ZOOM_GRID {
                    if zooms_contains(a, z) && zooms_contains(b, z) {
                        assert!(zooms_contains(&met, z), "meet dropped {z} for ({i}, {j})");
                    }
                }

                let mut joined = a.clone();
                joined.union_with(b.clone(), &domain);
                assert_zooms_invariants(&joined, "join");
                for &z in ZOOM_GRID {
                    if domain.contains(&z) && (zooms_contains(a, z) || zooms_contains(b, z)) {
                        assert!(zooms_contains(&joined, z), "join dropped {z} for ({i}, {j})");
                    }
                }
            }
        }
    }

    #[test]
    fn bounds_meet_join_and_narrow_are_sound() {
        let values = value_domain();
        let present_opts = [None, Some(false), Some(true)];
        let number_opts: Vec<Option<RangeInclusive<f64>>> = vec![
            None,
            Some(f64::NEG_INFINITY..=f64::INFINITY),
            Some(-0.0..=0.0),
            Some(0.0..=0.0),
            Some(5e-324..=1.0),
            Some(1.0..=1.0),
            Some(1.0_f64.next_up()..=f64::MAX),
            Some(f64::INFINITY..=f64::INFINITY),
        ];
        let excluded_opts: Vec<Vec<Value>> = vec![
            vec![],
            vec![Value::Null],
            vec![Value::Number(0.0)],
            vec![Value::Number(-0.0), Value::Number(1.0)],
            vec![Value::Number(f64::NAN), Value::from("1")],
            vec![Value::Number(f64::INFINITY)],
            (0..MAX_VALUES).map(|i| Value::Number(i as f64)).collect(),
        ];

        let mut samples = Vec::new();
        for &present in &present_opts {
            for numbers in &number_opts {
                for excluded in &excluded_opts {
                    samples.push(Bounds::from_parts(present, numbers.clone(), excluded.clone()));
                }
            }
        }

        // Check every sample with a representative subset of partners to keep runtime fast while
        // hitting all combinations of present, singleton/boundary ranges, and MAX_VALUES overflow.
        for a in &samples {
            for &present in &present_opts {
                for numbers in &number_opts {
                    for excluded in [&excluded_opts[0], &excluded_opts[1], &excluded_opts[2], &excluded_opts[6]] {
                        let b = Bounds::from_parts(present, numbers.clone(), excluded.clone());

                        // Meet soundness: if any concrete value satisfies both, intersect must succeed and keep it.
                        let mut met = a.clone();
                        let feasible = met.intersect(b.clone());
                        for v in &values {
                            if a.allows(v.as_ref()) && b.allows(v.as_ref()) {
                                assert!(feasible, "Bounds::intersect falsely impossible for {v:?}: {a:?} & {b:?}");
                                assert!(
                                    met.allows(v.as_ref()),
                                    "Bounds::intersect dropped {v:?}: {a:?} & {b:?} => {met:?}"
                                );
                            }
                        }

                        // Join soundness: any concrete value allowed by either must remain allowed.
                        let mut joined = a.clone();
                        joined.union(&b);
                        for v in &values {
                            if a.allows(v.as_ref()) || b.allows(v.as_ref()) {
                                assert!(
                                    joined.allows(v.as_ref()),
                                    "Bounds::union dropped {v:?}: {a:?} | {b:?} => {joined:?}"
                                );
                            }
                        }
                    }
                }
            }

            // Narrow soundness on finite allowed lists.
            let mut allowed: Vec<Value> = values.iter().filter_map(|v| v.clone()).collect();
            let before = allowed.clone();
            a.narrow(&mut allowed);
            for v in &values {
                let in_before = before.iter().any(|x| x.strict_eq(v.as_ref().unwrap_or(&Value::Null)));
                if in_before && a.allows(v.as_ref()) {
                    assert!(
                        allowed.iter().any(|x| x.strict_eq(v.as_ref().unwrap_or(&Value::Null))),
                        "Bounds::narrow dropped {v:?} under {a:?}"
                    );
                }
            }
        }
    }

    #[test]
    fn filter_constraints_meet_and_join_preserve_all_matching_states() {
        let domain = -1.0..24.0;
        let states = [
            FilterConstraints::unrestricted(&domain),
            FilterConstraints::unrestricted(&domain).presence("x", true),
            FilterConstraints::unrestricted(&domain).presence("x", false),
            FilterConstraints::unrestricted(&domain).membership("x", &[Value::Null, Value::Number(0.0)], false),
            FilterConstraints::unrestricted(&domain).membership("x", &[Value::Number(-0.0), Value::from("1")], true),
            FilterConstraints::unrestricted(&domain).compare("x", CmpOp::Ge, &Value::Number(0.0), false),
            FilterConstraints::unrestricted(&domain).compare("x", CmpOp::Lt, &Value::Number(1.0), false),
            FilterConstraints::unrestricted(&(0.0..0.0)), // impossible
        ];

        let values = value_domain();
        let props_list: Vec<crate::Properties> = values
            .iter()
            .map(|v| {
                let entries = v.clone().map(|val| (Arc::from("x"), val)).into_iter().collect();
                crate::Properties::Object(Arc::new(entries))
            })
            .collect();

        for a in &states {
            for b in &states {
                let mut met = a.clone();
                met.intersect(b.clone());
                let mut joined = a.clone();
                joined.union(b.clone(), &domain);

                for &z in &[-1.0, -0.0, 0.0, 5e-324, 8.0, 23.0] {
                    for (v, props) in values.iter().zip(&props_list) {
                        if a.may_match(z, props) && b.may_match(z, props) {
                            assert!(met.may_match(z, props), "meet dropped (z={z}, x={v:?}): {a:?} & {b:?}");
                            assert!(met.property_allows("x", v.as_ref()), "meet property_allows dropped {v:?}");
                        }
                        if domain.contains(&z) && (a.may_match(z, props) || b.may_match(z, props)) {
                            assert!(joined.may_match(z, props), "join dropped (z={z}, x={v:?}): {a:?} | {b:?}");
                            assert!(joined.property_allows("x", v.as_ref()), "join property_allows dropped {v:?}");
                        }
                    }
                }
            }
        }
    }
}
