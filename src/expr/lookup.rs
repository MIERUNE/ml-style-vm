//! Branch labels and lookup tables for constant arrays.
//! The AST retains literal values for dependency analysis and compilation.
use super::{Expr, Node};
use crate::{PropertyRef, Value, hash::HashMap, types::Type};
use alloc::boxed::Box;
use alloc::sync::Arc;

/// Bytecode expands each candidate into an equality check and a branch.
pub(crate) const MAX_INLINE_ITEMS: usize = 64;

#[derive(Debug)]
pub(crate) enum LiteralIndex {
    Strings(HashMap<Arc<str>, usize>),
    Numbers(HashMap<u64, usize>),
}

impl LiteralIndex {
    pub(crate) fn build(expr: &Expr) -> Option<Arc<Self>> {
        // Membership can run as bytecode. Avoid indexing its inline lists.
        Self::with_min_len(expr, MAX_INLINE_ITEMS + 1)
    }

    pub(crate) fn for_index_of(expr: &Expr, from: Option<&Expr>) -> Option<Arc<Self>> {
        // The index stores only the first occurrence. A starting offset can skip
        // that occurrence or raise an error and must be evaluated on every call.
        if from.is_some() {
            return None;
        }
        // index-of scans in the tree evaluator even for medium-sized lists.
        Self::with_min_len(expr, 24)
    }

    fn with_min_len(expr: &Expr, min_len: usize) -> Option<Arc<Self>> {
        let Node::Literal(Value::Array(items)) = &expr.node else { return None };
        if items.len() < min_len {
            return None;
        }
        let Type::Array(item, _) = &expr.ty else { return None };
        let index = match **item {
            Type::String => {
                let mut map = HashMap::with_capacity_and_hasher(items.len(), Default::default());
                for (i, value) in items.iter().enumerate() {
                    let Value::String(s) = value else { return None };
                    map.entry(s.clone()).or_insert(i);
                }
                Self::Strings(map)
            }
            Type::Number => {
                let mut map = HashMap::with_capacity_and_hasher(items.len(), Default::default());
                for (i, value) in items.iter().enumerate() {
                    let Value::Number(n) = value else { return None };
                    if !n.is_nan() {
                        map.entry(crate::hash::number_key(*n)).or_insert(i);
                    }
                }
                Self::Numbers(map)
            }
            _ => return None,
        };
        Some(Arc::new(index))
    }

    pub(crate) fn position(&self, needle: &Value) -> Option<usize> {
        match (self, needle) {
            (_, Value::String(s)) => self.string_position(s),
            (Self::Numbers(map), Value::Number(n)) => map.get(&crate::hash::number_key(*n)).copied(),
            _ => None,
        }
    }

    pub(crate) fn string_position(&self, text: &str) -> Option<usize> {
        let Self::Strings(map) = self else { return None };
        map.get(text).copied()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Cases {
    /// Integers, with `-0` read as `0`.
    Numbers(Arc<[(f64, u32)]>),
    Strings(Box<[(Box<str>, u32)]>),
}

impl Cases {
    /// Match without coercing the input. A different type selects the fallback.
    pub(crate) fn find(&self, value: PropertyRef<'_>) -> Option<usize> {
        match value {
            PropertyRef::Number(n) => self.number(n),
            PropertyRef::String(s) => self.string(&s),
            _ => None,
        }
    }

    #[cfg(feature = "archive")]
    pub(crate) fn valid(&self, outputs: usize) -> bool {
        match self {
            Self::Numbers(c) => Self::valid_numbers(c, outputs),
            Self::Strings(c) => c.iter().all(|x| (x.1 as usize) < outputs) && c.windows(2).all(|w| w[0].0 < w[1].0),
        }
    }

    // Binary search uses total_cmp after normalizing the query's signed zero.
    // The parser stores unique safe integers with positive zero.
    #[cfg(any(debug_assertions, test, feature = "internal-verify-vm", feature = "archive"))]
    pub(crate) fn valid_numbers(labels: &[(f64, u32)], outputs: usize) -> bool {
        labels.iter().all(|&(n, i)| {
            (i as usize) < outputs && n.abs() <= 9007199254740991.0 && (n as i64 as f64).to_bits() == n.to_bits()
        }) && labels.windows(2).all(|w| w[0].0 < w[1].0)
    }

    pub fn number(&self, n: f64) -> Option<usize> {
        let Cases::Numbers(c) = self else { return None };
        number_case(c, n)
    }

    pub fn string(&self, s: &str) -> Option<usize> {
        let Cases::Strings(c) = self else { return None };
        let i = c.binary_search_by(|(k, _)| (**k).cmp(s)).ok()?;
        Some(c[i].1 as usize)
    }

    pub fn len(&self) -> usize {
        match self {
            Cases::Numbers(c) => c.len(),
            Cases::Strings(c) => c.len(),
        }
    }
}

pub(crate) fn number_case(cases: &[(f64, u32)], number: f64) -> Option<usize> {
    // Adding zero turns -0 into 0. NaN equals no label.
    let number = number + 0.0;
    let index = cases.binary_search_by(|(key, _)| key.total_cmp(&number)).ok()?;
    Some(cases[index].1 as usize)
}

#[cfg(feature = "archive")]
variants!(Cases {
    0 => Numbers(a),
    1 => Strings(a),
});
