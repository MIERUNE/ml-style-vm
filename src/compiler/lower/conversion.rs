use super::*;

impl Lowering<'_> {
    pub(super) fn conversion(&mut self, e: &Expr, k: ResultKind) -> Option<NodeId> {
        Some(match &e.node {
            // Implicit image names never consult the image list.
            Node::Coercion { args, .. }
                if k == Image && matches!(args.as_slice(), [arg] if matches!(literal(arg), Some(Value::String(_)))) =>
            {
                self.constant(Image, &e.evaluate(&EvalContext::default()).ok()?)?
            }
            Node::Coercion { args, .. } | Node::Assertion { args, .. }
                if self.state.is_some()
                    && args.len() == 1
                    && matches!(unwrapped(&args[0])?.node, Node::GlobalState(_)) =>
            {
                // Use the AST's conversions (including CSS colors). An invalid
                // conversion must still fail only if its branch is selected.
                self.inputs.uses_globals = true;
                let mut ctx = EvalContext::default();
                ctx.environment.globals.global_state = self.state.cloned().map(crate::GlobalState);
                let Ok(v) = e.evaluate(&ctx) else {
                    return Some(self.arena.guard(self.arena.lit(0.), self.arena.lit(0.)));
                };
                self.constant(k, &v)?
            }
            Node::Assertion { args, .. }
                if args.len() <= 64 && matches!((&e.ty, k), (Type::Number, Number) | (Type::Boolean, Boolean)) =>
            {
                let (last, first) = args.split_last()?;
                let mut r = if first.is_empty() { self.lower(last, k)? } else { self.lower_conditional(last, k)? };
                for a in first.iter().rev() {
                    let (ty, value) = self.read(get(a)?)?;
                    r = self.arena.branch(self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(check_kind(k)?)), value, r);
                }
                r
            }
            Node::Coercion { args, .. } if e.ty == Type::Boolean && k == Boolean => {
                let [arg] = args.as_slice() else { return None };
                let slot = match get(arg)? {
                    InputSource::Field(field) => self.inputs.field(field)?,
                    InputSource::Id => self.inputs.id()?,
                    InputSource::State(key) => self.inputs.state(key)?,
                    InputSource::Global(_) => return None,
                };
                self.arena.push(Op::Truthy { slot, empty: self.inputs.string("") })
            }
            Node::Coercion { args, .. } if e.ty == Type::Number && k == Number => {
                // Numbers, booleans, null and missing properties already carry
                // their numeric value. Strings, arrays and NaN need the full
                // conversion rules, including any later fallback arguments.
                let (ty, x) = self.read(get(args.first()?)?)?;
                let number = self.arena.guard(self.arena.cmp(CmpOp::Eq, x, x), x);
                self.arena.guard(self.arena.cmp(CmpOp::Le, ty, self.arena.lit(BOOL)), number)
            }
            _ => return None,
        })
    }
}
