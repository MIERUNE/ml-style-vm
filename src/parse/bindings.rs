//! Resolve let bindings at parse time. Only the compiled expressions outlive the input.

use super::{J, ParseCtx, js_typeof};
use crate::expr::{Binding, Expr, Node};
use crate::hash::HashMap;
use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;

// See docs/measurements/let-bindings.md for the cost of dense and sparse reads.
const MIN_INDEXED_BINDINGS: usize = 64;

pub(super) struct Scope<'a> {
    parent: Option<&'a Scope<'a>>,
    bindings: &'a [(&'a str, Arc<Expr>)],
    index: Option<HashMap<&'a str, &'a Arc<Expr>>>,
}

fn resolve_binding(mut scope: Option<&Scope<'_>>, name: &str) -> Option<Arc<Expr>> {
    while let Some(current) = scope {
        let found = match &current.index {
            Some(index) => index.get(name).copied(),
            None => current.bindings.iter().rfind(|(key, _)| *key == name).map(|(_, expr)| expr),
        };
        if let Some(expression) = found {
            return Some(expression.clone());
        }
        scope = current.parent;
    }
    None
}

impl ParseCtx<'_> {
    pub(super) fn parse_let(&self, args: &[J]) -> Option<Expr> {
        if args.len() < 4 {
            return self.fail(format!("Expected at least 3 arguments, but found {} instead.", args.len() - 1), &[]);
        }
        let mut bindings = Vec::with_capacity((args.len() - 1) / 2);
        let mut i = 1;
        while i < args.len() - 1 {
            let Some(name) = args[i].as_str() else {
                return self.fail(format!("Expected string, but found {} instead.", js_typeof(&args[i])), &[i]);
            };
            if name.chars().any(|c| !(c.is_ascii_alphanumeric() || c == '_')) {
                return self.fail("Variable names must contain only alphanumeric characters or '_'.", &[i]);
            }
            let value = self.parse_at(&args[i + 1], i + 1, None)?;
            bindings.push((name, Arc::new(value)));
            i += 2;
        }
        let body_index = args.len() - 1;
        // Avoid an extra allocation for small scopes. In wide scopes, looking up each
        // binding once by reverse scan would compare names quadratically.
        // Borrow the Arcs so the index does not count as a runtime reference.
        let index = (bindings.len() >= MIN_INDEXED_BINDINGS).then(|| {
            let mut index = HashMap::with_capacity_and_hasher(bindings.len(), Default::default());
            for (name, expr) in &bindings {
                index.insert(*name, expr); // Last definition wins, as in rfind.
            }
            index
        });
        let scope = Scope { parent: self.scope, bindings: &bindings, index };
        let mut body = self.child(body_index, self.expected.clone());
        body.scope = Some(&scope);
        let result = body.parse_expression(&args[body_index], None)?;
        drop(scope);
        // The parser only borrowed the bindings. Each surviving reference is a
        // var that can read the binding at runtime. Only a binding read from
        // several places needs a memoization slot. A single var evaluates its
        // binding in place, and unused expressions remain for dependency analysis.
        let bindings = bindings
            .into_iter()
            .map(|(_, expression)| Binding { referenced: Arc::strong_count(&expression) > 2, expression })
            .collect();
        Some(Expr { ty: result.ty.clone(), node: Node::Let { bindings, result: Box::new(result) } })
    }

    pub(super) fn parse_var(&self, args: &[J]) -> Option<Expr> {
        let (2, Some(name)) = (args.len(), args.get(1).and_then(J::as_str)) else {
            return self.fail("'var' expression requires exactly one string literal argument.", &[]);
        };
        match resolve_binding(self.scope, name) {
            Some(bound) => Some(Expr {
                ty: bound.ty.clone(),
                node: Node::Var { bound, name: name.into(), key: self.argument_path() },
            }),
            None => self.fail(
                format!("Unknown variable \"{name}\". Make sure \"{name}\" has been bound in an enclosing \"let\" expression before using it."),
                &[1],
            ),
        }
    }
}
