use super::{Object, Value};
use crate::hash::HashSet;
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::iter::Zip;
use core::slice::Iter;

type Entries<'a> = indexmap::map::Iter<'a, Arc<str>, Value>;

// Keep one cursor per level, even for very wide containers. Lengths are checked
// before pushing a frame so zip cannot hide missing entries.
enum Frame<'a> {
    Arrays(Zip<Iter<'a, Value>, Iter<'a, Value>>),
    Objects(Zip<Entries<'a>, Entries<'a>>),
}

/// Scratch for one comparison. Stop at the first mismatch, including when
/// comparing the effective overrides of a global-state snapshot.
#[derive(Default)]
pub(crate) struct StructuralEq<'a> {
    stack: Vec<Frame<'a>>,
    seen: HashSet<(*const (), *const ())>,
}

impl<'a> StructuralEq<'a> {
    pub(crate) fn values(&mut self, a: &'a Value, b: &'a Value) -> bool {
        self.visit(a, b) && self.finish()
    }

    pub(super) fn objects(mut self, a: &'a Object, b: &'a Object) -> bool {
        if core::ptr::eq(a, b) {
            return true;
        }
        self.push_objects(a, b) && self.finish()
    }

    fn push_objects(&mut self, a: &'a Object, b: &'a Object) -> bool {
        if a.len() != b.len() {
            return false;
        }
        self.stack.push(Frame::Objects(a.0.iter().zip(b.0.iter())));
        true
    }

    // Both roots stay borrowed throughout the walk, so these allocation addresses
    // cannot be reused. A shared node can be paired with different peers.
    fn skip<T: ?Sized>(&mut self, a: &'a Arc<T>, b: &'a Arc<T>) -> bool {
        Arc::ptr_eq(a, b) || !self.seen.insert((Arc::as_ptr(a).cast(), Arc::as_ptr(b).cast()))
    }

    fn visit(&mut self, a: &'a Value, b: &'a Value) -> bool {
        match (a, b) {
            (Value::Array(x), Value::Array(y))
            | (Value::VariableAnchorOffsetCollection(x), Value::VariableAnchorOffsetCollection(y)) => {
                if x.len() != y.len() {
                    return false;
                }
                if !self.skip(x, y) {
                    self.stack.push(Frame::Arrays(x.iter().zip(y.iter())));
                }
                true
            }
            (Value::Object(x), Value::Object(y)) => self.skip(x, y) || self.push_objects(x, y),
            _ => a.leaf_eq(b),
        }
    }

    fn finish(&mut self) -> bool {
        while let Some(frame) = self.stack.last_mut() {
            let next = match frame {
                Frame::Arrays(items) => items.next(),
                Frame::Objects(entries) => match entries.next() {
                    Some(((ka, a), (kb, b))) if ka == kb => Some((a, b)),
                    Some(_) => return false,
                    None => None,
                },
            };
            if let Some((a, b)) = next {
                if !self.visit(a, b) {
                    return false;
                }
            } else {
                self.stack.pop();
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::GlobalState;

    fn object(entries: impl IntoIterator<Item = (&'static str, Value)>) -> Arc<Object> {
        Arc::new(entries.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }

    #[test]
    fn deeply_nested_values_compare_without_recursion() {
        fn chain(leaf: f64) -> Vec<Value> {
            let mut levels = vec![Value::Number(leaf)];
            for i in 0..16_384 {
                let child = levels.last().unwrap().clone();
                levels.push(match i % 3 {
                    0 => Value::Array(Arc::from([child])),
                    1 => Value::Object(object([("child", child)])),
                    _ => Value::VariableAnchorOffsetCollection(Arc::from([child])),
                });
            }
            // Retain each level and release parents first so Drop is shallow too.
            levels.reverse();
            levels
        }
        let a = chain(0.);
        let b = chain(0.);
        let c = chain(-0.);
        assert!(a[0].structural_eq(&b[0]));
        assert!(!a[0].structural_eq(&c[0]));
        assert!(!a[0].cache_eq(&b[0]));
    }

    #[test]
    fn shared_dag_visits_each_container_pair_once() {
        fn dag() -> Value {
            let mut v = Value::Number(f64::NAN);
            for i in 0..60 {
                v = match i % 3 {
                    0 => Value::Array(Arc::from([v.clone(), v])),
                    1 => Value::VariableAnchorOffsetCollection(Arc::from([v.clone(), v])),
                    _ => Value::Object(object([("a", v.clone()), ("b", v)])),
                };
            }
            v
        }
        let (a, b) = (dag(), dag());
        let mut comparison = StructuralEq::default();
        assert!(comparison.values(&a, &b));
        assert_eq!(comparison.seen.len(), 60);
        let (Value::Object(a), Value::Object(b)) = (a, b) else { unreachable!() };
        assert!(a.structural_eq(&b));
        let left = GlobalState::from(a);
        let right = GlobalState::from(b);
        assert!(left.structural_eq(&right));
        assert!(!left.cache_eq(&right));
    }

    #[test]
    fn same_node_with_different_peers_is_compared_again() {
        let child = |n| Value::Array(Arc::from([Value::Number(n)]));
        let shared = child(1.);
        let a = object([("a", shared.clone()), ("b", shared)]);
        let b = object([("a", child(1.)), ("b", child(2.))]);
        assert!(!a.structural_eq(&b));
        assert!(!b.structural_eq(&a));
        let shorter = object([("a", child(1.))]);
        assert!(!a.structural_eq(&shorter));
        assert!(!child(1.).structural_eq(&Value::Array(Arc::from([]))));
        assert!(!child(1.).structural_eq(&Value::VariableAnchorOffsetCollection(Arc::from([Value::Number(1.)]))));
    }
}
