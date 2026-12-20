use super::*;

// `typeof` of an input.
fn type_of(e: &Expr) -> Option<InputSource<'_>> {
    match &e.node {
        Node::Compound { name, args, .. } if *name == "typeof" && args.len() == 1 => get(&args[0]),
        _ => None,
    }
}
// A single-argument string assertion of an input, which fails with an
// error unless the input is a string. Comparisons against a string literal
// assert their other operand implicitly.
fn asserted_string(e: &Expr) -> Option<InputSource<'_>> {
    match &e.node {
        Node::Assertion { args, .. } if e.ty == Type::String && args.len() == 1 => get(&args[0]),
        _ => None,
    }
}
// A single-argument number assertion of an input, which fails with an
// error unless the input is a number.
fn asserted_number(e: &Expr) -> Option<InputSource<'_>> {
    match &e.node {
        Node::Assertion { args, .. } if e.ty == Type::Number && args.len() == 1 => get(&args[0]),
        _ => None,
    }
}

impl Lowering<'_> {
    pub(super) fn typeof_in(&mut self, needle: &Expr, items: &[Value]) -> Option<NodeId> {
        let field = type_of(needle)?;
        let (mut null, mut num, mut boolean, mut string) = (false, false, false, false);
        for item in items {
            let Value::String(name) = item else { continue };
            match &**name {
                "null" => null = true,
                "number" => num = true,
                "boolean" => boolean = true,
                "string" => string = true,
                // Non-primitive types share OTHER, so fall back rather than over-match.
                _ => return None,
            }
        }
        let (ty, _) = self.read(field)?;
        if !(null || num || boolean || string) {
            return Some(self.arena.lit(0.));
        }
        Some(match (null, num, boolean, string) {
            (true, true, true, true) => self.arena.cmp(CmpOp::Le, ty, self.arena.lit(STR)),
            // Exact pattern emitted by `style::migrate` for legacy `in`/`!in` filters.
            (false, true, true, true) => self.arena.branch(
                self.arena.cmp(CmpOp::Ge, ty, self.arena.lit(NUM)),
                self.arena.cmp(CmpOp::Le, ty, self.arena.lit(STR)),
                self.arena.lit(0.),
            ),
            _ => {
                let mut result = self.arena.lit(0.);
                if string {
                    result = self.arena.branch(
                        self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(STR)),
                        self.arena.lit(1.),
                        result,
                    );
                }
                if boolean {
                    result = self.arena.branch(
                        self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(BOOL)),
                        self.arena.lit(1.),
                        result,
                    );
                }
                if num {
                    result = self.arena.branch(
                        self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(NUM)),
                        self.arena.lit(1.),
                        result,
                    );
                }
                if null {
                    result = self.arena.branch(
                        self.arena.cmp(CmpOp::Le, ty, self.arena.lit(NULL)),
                        self.arena.lit(1.),
                        result,
                    );
                }
                result
            }
        })
    }

    pub(super) fn equal_value(&mut self, ty: NodeId, value: NodeId, v: &Value) -> Option<NodeId> {
        let (t, x) = match v {
            Value::Number(n) => (NUM, *n),
            Value::String(s) => (STR, self.inputs.string(s)),
            Value::Bool(b) => (BOOL, flag(*b)),
            Value::Null => return Some(self.arena.cmp(CmpOp::Le, ty, self.arena.lit(NULL))),
            _ => return None,
        };
        Some(self.arena.branch(
            self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(t)),
            self.arena.cmp(CmpOp::Eq, value, self.arena.lit(x)),
            self.arena.lit(0.),
        ))
    }
    pub(super) fn membership(&mut self, ty: NodeId, x: NodeId, items: &[Value]) -> Option<NodeId> {
        if let Some(result) = self.string_array_lookup(ty, x, items, Boolean) {
            return Some(result);
        }
        if items.len() > MAX_INLINE_ITEMS {
            return None;
        }
        let mut result = self.arena.lit(0.);
        for item in items.iter().rev() {
            result = self.arena.branch(self.equal_value(ty, x, item)?, self.arena.lit(1.), result);
        }
        Some(result)
    }

    pub(super) fn comparison(&mut self, op: CmpOp, lhs: &Expr, rhs: &Expr, on_error: Option<bool>) -> Option<NodeId> {
        let bound = self.state.map(Arc::as_ref);
        // An assertion error ends the predicate with a known value, so a
        // failed type check need not leave the compiled code.
        if let Some(value) = on_error {
            for (a, b, swap) in [(lhs, rhs, false), (rhs, lhs, true)] {
                if let (Some(f), Some(Value::Number(n))) = (asserted_number(a), fixed(b, bound)) {
                    let (ty, x) = self.read(f)?;
                    let (x, y) = if swap { (self.arena.lit(*n), x) } else { (x, self.arena.lit(*n)) };
                    return Some(self.arena.branch(
                        self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(NUM)),
                        self.arena.cmp(op, x, y),
                        self.arena.lit(flag(value)),
                    ));
                }
            }
        }
        if !op.is_order() {
            // typeof never names these four types for any other tag.
            for (a, b) in [(lhs, rhs), (rhs, lhs)] {
                if let (Some(f), Some(Value::String(name))) = (type_of(a), fixed(b, bound)) {
                    let (ty, _) = self.read(f)?;
                    let eq = match &**name {
                        "null" => self.arena.cmp(CmpOp::Le, ty, self.arena.lit(NULL)),
                        "number" => self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(NUM)),
                        "string" => self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(STR)),
                        "boolean" => self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(BOOL)),
                        _ => return None,
                    };
                    return Some(if op == CmpOp::Eq { eq } else { self.arena.cmp(CmpOp::Eq, eq, self.arena.lit(0.)) });
                }
            }
            for (a, b) in [(lhs, rhs), (rhs, lhs)] {
                let Some(field) = get(a) else { continue };
                let eq = if let Some(v) = fixed(b, bound) {
                    let (ty, value) = self.read(field)?;
                    self.equal_value(ty, value, v)?
                } else if let (InputSource::Field(InputField::Property(key)), Some(InputSource::Global(global))) =
                    (field, get(b))
                {
                    self.arena.data(self.inputs.global(global, Some(key))?)
                } else {
                    continue;
                };
                return Some(if op == CmpOp::Eq { eq } else { self.arena.cmp(CmpOp::Eq, eq, self.arena.lit(0.)) });
            }
        }
        // Ordering a property against a string fails unless the value is a string.
        // Where an error decides the predicate, produce `value` directly; otherwise
        // guard on the string tag so non-strings bail to the tree evaluator with
        // the exact error (and `FilterBatch::supports` still sees compiled bytecode).
        if op.is_order() {
            for (a, b, swap) in [(lhs, rhs, false), (rhs, lhs, true)] {
                if let (Some(InputSource::Field(InputField::Property(key))), Some(Value::String(s))) =
                    (asserted_string(a).or_else(|| get(a)), fixed(b, bound))
                {
                    return self.string_order(if swap { mirrored(op) } else { op }, key, s, on_error.map(flag));
                }
            }
        }
        let ty = if !op.is_order() && lhs.ty == Type::Boolean && rhs.ty == Type::Boolean { Boolean } else { Number };
        Some(self.arena.cmp(op, self.lower(lhs, ty)?, self.lower(rhs, ty)?))
    }

    // `property <op> s` for a string literal `s`. A string compares by its rank among
    // the program's ordering literals. Any other value produces `otherwise`, or bails
    // to the tree evaluator when `otherwise` is `None`. The rank is read under a string
    // tag test, never a number guard, so numeric range tables (`number_test`) cannot
    // mistake an order slot for a number.
    pub(super) fn string_order(&mut self, op: CmpOp, key: Arc<str>, s: &str, otherwise: Option<f64>) -> Option<NodeId> {
        let i = self.inputs.field(InputField::PropertyOrder(key))?;
        let threshold = self.inputs.order_threshold(self.arena, s)?;
        let test = self.arena.test(i, STR);
        let cmp = self.arena.cmp(op, self.arena.data(i), threshold);
        Some(match otherwise {
            Some(value) => self.arena.branch(test, cmp, self.arena.lit(value)),
            None => self.arena.guard(test, cmp),
        })
    }
}

// `a <op> b` holds exactly when `b <mirrored op> a` does.
fn mirrored(op: CmpOp) -> CmpOp {
    match op {
        CmpOp::Lt => CmpOp::Gt,
        CmpOp::Gt => CmpOp::Lt,
        CmpOp::Le => CmpOp::Ge,
        CmpOp::Ge => CmpOp::Le,
        other => other,
    }
}
