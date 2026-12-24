//! Property restrictions that a finite list of possible `get` results cannot express.
use super::{FilterConstraints, MAX_VALUES};
use crate::{Properties, Value, expr::CmpOp};
use alloc::vec::Vec;
use core::ops::RangeInclusive;

#[derive(Clone, Debug, Default)]
pub(super) struct Bounds {
    present: Option<bool>,
    numbers: Option<RangeInclusive<f64>>,
    excluded: Vec<Value>,
}

fn intersection(a: &RangeInclusive<f64>, b: &RangeInclusive<f64>) -> RangeInclusive<f64> {
    a.start().max(*b.start())..=a.end().min(*b.end())
}

// A disjunction may span a gap. Keep the smallest enclosing interval.
fn hull(a: &RangeInclusive<f64>, b: &RangeInclusive<f64>) -> RangeInclusive<f64> {
    a.start().min(*b.start())..=a.end().max(*b.end())
}

impl Bounds {
    #[cfg(test)]
    pub(super) fn from_parts(
        present: Option<bool>,
        numbers: Option<RangeInclusive<f64>>,
        excluded: Vec<Value>,
    ) -> Self {
        Self { present, numbers, excluded }
    }

    pub(super) fn allows(&self, value: Option<&Value>) -> bool {
        self.present.is_none_or(|p| p == value.is_some())
            && self
                .numbers
                .as_ref()
                .is_none_or(|range| value.and_then(Value::as_f64).is_some_and(|n| range.contains(&n)))
            && !self.excluded.iter().any(|v| v.strict_eq(value.unwrap_or(&Value::Null)))
    }

    fn allows_get(&self, value: &Value) -> bool {
        self.allows(Some(value)) || (value.is_null() && self.allows(None))
    }

    pub(super) fn intersect(&mut self, other: Self) -> bool {
        if let Some(p) = other.present {
            if self.present.is_some_and(|old| p != old) {
                return false;
            }
            self.present = Some(p);
        }
        if self.excluded.len() + other.excluded.len() <= MAX_VALUES {
            self.excluded.extend(other.excluded);
        }
        if let Some(range) = other.numbers {
            let existing = self.numbers.get_or_insert(f64::NEG_INFINITY..=f64::INFINITY);
            *existing = intersection(existing, &range);
        }
        if let Some(range) = &self.numbers {
            if range.is_empty() {
                return false;
            }
            if range.start() == range.end() {
                return self.allows(Some(&Value::Number(*range.start())));
            }
        }
        self.present != Some(false) || self.allows(None)
    }

    pub(super) fn union(&mut self, other: &Self) {
        if self.present != other.present {
            self.present = None;
        }
        self.numbers = self.numbers.as_ref().zip(other.numbers.as_ref()).map(|(a, b)| hull(a, b));
        self.excluded.retain(|a| other.excluded.iter().any(|b| a.strict_eq(b)));
    }

    pub(super) fn narrow(&self, allowed: &mut Vec<Value>) {
        allowed.retain(|v| self.allows_get(v));
    }
}

fn contains(allowed: &[Value], value: Option<&Value>) -> bool {
    allowed.iter().any(|v| v.strict_eq(value.unwrap_or(&Value::Null)))
}

impl FilterConstraints {
    /// Could a match have this value for `key`? Pass `None` for a missing
    /// property and `Some(&Value::Null)` for a present property holding null.
    pub fn property_allows(&self, key: &str, value: Option<&Value>) -> bool {
        !self.is_impossible()
            && self.bounds.get(key).is_none_or(|b| b.allows(value))
            && self.property_values(key).is_none_or(|allowed| contains(allowed, value))
    }

    /// Inclusive bounds on representable numbers imposed by numeric comparisons.
    /// `None` means no interval was inferred. Also check [`Self::property_values`]
    /// for a finite list and [`Self::property_allows`] for exclusions inside the bounds.
    pub fn property_number_range(&self, key: &str) -> Option<&RangeInclusive<f64>> {
        self.bounds.get(key)?.numbers.as_ref()
    }

    /// Reject a feature outside these necessary conditions. Use a finite zoom and
    /// complete feature properties. A positive result still requires evaluation.
    pub fn may_match(&self, zoom: f64, properties: &Properties) -> bool {
        !zoom.is_finite()
            || (self.zoom_ranges().iter().any(|r| r.contains(&zoom))
                && self.values.iter().all(|(k, allowed)| {
                    contains(allowed, properties.get(k).map(crate::PropertyRef::to_value).as_ref())
                })
                && self
                    .bounds
                    .iter()
                    .all(|(k, b)| b.allows(properties.get(k).map(crate::PropertyRef::to_value).as_ref())))
    }

    pub(super) fn presence(mut self, key: &str, present: bool) -> Self {
        if !present {
            self = self.restrict(key, &[Value::Null]);
        }
        self.bounds.entry(key.into()).or_default().present = Some(present);
        self
    }

    pub(super) fn membership(mut self, key: &str, items: &[Value], negated: bool) -> Self {
        if !negated {
            return self.restrict(key, items);
        }
        if items.len() <= MAX_VALUES {
            self.bounds.entry(key.into()).or_default().excluded = items.to_vec();
        }
        self
    }

    pub(super) fn compare(mut self, key: &str, op: CmpOp, value: &Value, negated: bool) -> Self {
        use CmpOp::*;
        if matches!(op, Eq | Ne) {
            return self.membership(key, core::slice::from_ref(value), (op == Ne) != negated);
        }
        // Negating an order comparison can also admit NaN and, in legacy
        // filters, values of a different type. Do not reverse that bound.
        if !negated
            && let Value::Number(n) = value
            && n.is_finite()
        {
            let bounds = self.bounds.entry(key.into()).or_default();
            bounds.present = Some(true);
            bounds.numbers = Some(order_bounds(op, *n));
        }
        self
    }
}

fn order_bounds(op: CmpOp, n: f64) -> RangeInclusive<f64> {
    match op {
        CmpOp::Lt => f64::NEG_INFINITY..=n.next_down(),
        CmpOp::Le => f64::NEG_INFINITY..=n,
        CmpOp::Gt => n.next_up()..=f64::INFINITY,
        CmpOp::Ge => n..=f64::INFINITY,
        CmpOp::Eq | CmpOp::Ne => unreachable!(),
    }
}

#[cfg(kani)]
#[kani::proof]
fn property_bounds() {
    let n: f64 = kani::any();
    kani::assume(n.is_finite());
    let x: f64 = kani::any();
    assert_eq!(order_bounds(CmpOp::Lt, n).contains(&x), x < n);
    assert_eq!(order_bounds(CmpOp::Le, n).contains(&x), x <= n);
    assert_eq!(order_bounds(CmpOp::Gt, n).contains(&x), x > n);
    assert_eq!(order_bounds(CmpOp::Ge, n).contains(&x), x >= n);
}

#[cfg(kani)]
fn numeric_interval() -> RangeInclusive<f64> {
    let lo: f64 = kani::any();
    let hi: f64 = kani::any();
    // Empty intervals are allowed. NaNs cannot be generated as endpoints.
    kani::assume(!lo.is_nan() && !hi.is_nan());
    lo..=hi
}

#[cfg(kani)]
#[kani::proof]
fn numeric_intersection_sound() {
    let a = numeric_interval();
    let b = numeric_interval();
    let x: f64 = kani::any();
    let result = intersection(&a, &b);
    assert_eq!(result.contains(&x), a.contains(&x) && b.contains(&x));
    assert_eq!(result.is_empty(), a.is_empty() || b.is_empty() || a.end() < b.start() || b.end() < a.start());
}

#[cfg(kani)]
#[kani::proof]
fn numeric_union_sound() {
    let a = numeric_interval();
    let b = numeric_interval();
    let x: f64 = kani::any();
    let result = hull(&a, &b);
    if a.contains(&x) || b.contains(&x) {
        assert!(result.contains(&x));
    }
    assert!(result.start() == a.start() || result.start() == b.start());
    assert!(result.end() == a.end() || result.end() == b.end());
}
