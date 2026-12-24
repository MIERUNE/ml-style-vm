//! Lazy values for active `let` scopes. Keep the cache off the compiled
//! expression and the caller's context so neither retains feature data.

use super::{Binding, EvalContext, EvalResult, Expr, MAX_BOUND_BYTES, Value, bound_too_large};
use alloc::sync::Arc;
use alloc::vec::Vec;
use core::cell::RefCell;

struct Slot {
    // The enclosing let owns the Arc for the lifetime of the scope. The
    // address identifies a binding across shadowing and is never dereferenced.
    expression: *const Expr,
    result: Option<EvalResult>,
    charged_bytes: usize,
}

#[derive(Default)]
struct Bindings {
    slots: Vec<Slot>,
    held_bytes: usize,
}

/// One tree evaluation, including the lazy bindings of its active let scopes.
/// Callback re-entry gets a fresh stack, even on the same thread.
pub(crate) struct TreeContext<'a> {
    input: &'a EvalContext<'a>,
    active: RefCell<Bindings>,
    pub(crate) spatial: Option<&'a crate::spatial::SpatialRow<'a>>,
}

impl<'a> TreeContext<'a> {
    pub(crate) fn new(input: &'a EvalContext<'a>) -> Self {
        Self { input, active: RefCell::default(), spatial: None }
    }
}

impl<'a> core::ops::Deref for TreeContext<'a> {
    type Target = EvalContext<'a>;

    fn deref(&self) -> &Self::Target {
        self.input
    }
}

pub(super) struct Scope<'a> {
    active: &'a RefCell<Bindings>,
    start: usize,
}

impl<'a> Scope<'a> {
    pub(super) fn enter(ctx: &'a TreeContext, bindings: &[Binding]) -> Self {
        let mut active = ctx.active.borrow_mut();
        let start = active.slots.len();
        for binding in bindings {
            if binding.referenced {
                active.slots.push(Slot {
                    expression: Arc::as_ptr(&binding.expression),
                    result: None,
                    charged_bytes: 0,
                });
            }
        }
        Self { start, active: &ctx.active }
    }
}

impl Drop for Scope<'_> {
    fn drop(&mut self) {
        let mut active = self.active.borrow_mut();
        // An outer binding can be evaluated for the first time inside
        // this scope. Release only values owned by the departing slots.
        let released: usize = active.slots.drain(self.start..).map(|slot| slot.charged_bytes).sum();
        active.held_bytes -= released;
    }
}

pub(super) fn resolve(bound: &Arc<Expr>, ctx: &TreeContext, name: &str, key: &str) -> EvalResult {
    let index = {
        let active = ctx.active.borrow();
        let Some(index) = active.slots.iter().rposition(|slot| slot.expression == Arc::as_ptr(bound)) else {
            // A binding read by a single var has no slot. Constant folding
            // can also evaluate a variable outside its enclosing let.
            drop(active);
            return bound.eval(ctx);
        };
        if let Some(result) = &active.slots[index].result {
            return result.clone();
        }
        index
    };

    // Nested evaluations can push and pop slots above this one. Release
    // the RefCell borrow before recursing and use the stable index afterward.
    let mut result = bound.eval(ctx);
    let mut active = ctx.active.borrow_mut();
    let bytes = result.as_ref().map_or(0, estimated_bytes);
    if bytes > MAX_BOUND_BYTES - active.held_bytes {
        result = Err(bound_too_large(name, key));
    } else {
        active.held_bytes += bytes;
        active.slots[index].charged_bytes = bytes;
    }
    active.slots[index].result = Some(result.clone());
    result
}

// Charge strings and formatted text by length. For arrays use a flat
// per-element estimate so sharing a large array does not require a traversal.
fn estimated_bytes(value: &Value) -> usize {
    let base = size_of::<Value>();
    let payload = match value {
        Value::String(text) => text.len(),
        Value::Color(_) => size_of::<crate::color::Color>(),
        Value::Padding(_) => size_of::<[f64; 4]>(),
        Value::Array(items) => items.len().saturating_mul(base + 16),
        Value::Formatted(label) => label
            .sections
            .iter()
            .fold(0usize, |size, section| size.saturating_add(base).saturating_add(section.text.len())),
        _ => 0,
    };
    base.saturating_add(payload)
}
