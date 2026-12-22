use super::*;

impl Lowering<'_> {
    pub(super) fn compound(
        &mut self,
        name: &str,
        args: &[Expr],
        k: ResultKind,
        on_error: Option<bool>,
    ) -> Option<NodeId> {
        Some(match (name, k) {
            ("zoom", Number) => match self.zoom {
                // A half-open interval cannot distinguish signed zeroes.
                Some(z) if z != 0. => self.arena.lit(z),
                _ => self.arena.data(self.inputs.field(InputField::Zoom)?),
            },
            ("+" | "*", Number) => {
                let (op, mut r) =
                    if name == "+" { (Bin::Add, self.arena.lit(0.)) } else { (Bin::Mul, self.arena.lit(1.)) };
                for a in args {
                    r = self.arena.bin(op, r, self.lower(a, Number)?);
                }
                r
            }
            ("min" | "max", Number) => {
                let op = if name == "min" { Bin::Min } else { Bin::Max };
                let (first, rest) = args.split_first()?;
                let mut r = self.lower(first, Number)?;
                for arg in rest {
                    r = self.arena.bin(op, r, self.lower(arg, Number)?);
                }
                r
            }
            (_, Number) if args.len() == 1 => {
                self.arena.push(Op::Unary(Unary::from_name(name)?, self.lower(&args[0], Number)?))
            }
            ("%", Number) => self.arena.bin(Bin::Rem, self.lower(&args[0], Number)?, self.lower(&args[1], Number)?),
            ("^", Number) => self.arena.bin(Bin::Pow, self.lower(&args[0], Number)?, self.lower(&args[1], Number)?),
            ("-" | "/", Number) => self.arena.bin(
                if name == "-" { Bin::Sub } else { Bin::Div },
                self.lower(&args[0], Number)?,
                self.lower(&args[1], Number)?,
            ),
            ("filter-has-id", Boolean) => {
                self.arena.cmp(CmpOp::Ne, self.read(InputSource::Id)?.0, self.arena.lit(NULL))
            }
            ("filter-id-==", Boolean) => {
                let (ty, x) = self.read(InputSource::Id)?;
                self.equal_value(ty, x, literal(&args[0])?)?
            }
            ("filter-id-in", Boolean) => {
                let Value::Array(items) = literal(&args[0])? else { return None };
                let (ty, x) = self.read(InputSource::Id)?;
                self.membership(ty, x, items)?
            }
            ("has" | "filter-has", Boolean) if args.len() == 1 => {
                self.arena.cmp(CmpOp::Ne, self.arena.tag(self.inputs.field(prop(&args[0])?)?), self.arena.lit(MISSING))
            }
            ("!", Boolean) => {
                self.on_error = on_error.map(|v| !v);
                self.arena.cmp(CmpOp::Eq, self.lower(&args[0], Boolean)?, self.arena.lit(0.))
            }
            ("all" | "any", Boolean) => {
                let all = name == "all";
                let mut r = self.arena.lit(flag(all));
                for (j, arg) in args.iter().enumerate().rev() {
                    // An operand that evaluates to `value` short-circuits to `value`
                    // unless it is the last one. The others continue to later operands.
                    self.on_error = on_error.filter(|&value| value != all || j + 1 == args.len());
                    let t = if j == 0 { self.lower(arg, Boolean)? } else { self.lower_conditional(arg, Boolean)? };
                    r = if all {
                        self.arena.branch(t, r, self.arena.lit(0.))
                    } else {
                        self.arena.branch(t, self.arena.lit(1.), r)
                    };
                }
                r
            }
            ("is-supported-script", Boolean) if args.len() == 1 && !self.conditional => {
                // Context slots are deduplicated. Two occurrences must still
                // observe two calls, even when they ask about the same text.
                if self.inputs.reads_supported_script() {
                    return None;
                }
                let raw = unwrapped(&args[0])?;
                let (stringify, inner) = match &raw.node {
                    Node::Assertion { args: inner, .. } if raw.ty == Type::String && inner.len() == 1 => {
                        (false, unwrapped(&inner[0])?)
                    }
                    Node::Coercion { args: inner, .. } if raw.ty == Type::String && inner.len() == 1 => {
                        (true, unwrapped(&inner[0])?)
                    }
                    _ => (false, raw),
                };
                let slot = if let Some(v) = fixed(inner, self.state.map(Arc::as_ref)) {
                    if let Value::String(s) = v {
                        self.inputs.supported_script_literal(s.clone())?
                    } else if stringify && matches!(v, Value::Null | Value::Number(_) | Value::Bool(_)) {
                        self.inputs.supported_script_literal(v.to_js_string().into())?
                    } else {
                        return None;
                    }
                } else {
                    match get(inner)? {
                        InputSource::Field(InputField::Property(key)) => self.inputs.transform(
                            key,
                            if stringify {
                                InputTransform::SupportedScriptStringify
                            } else {
                                InputTransform::SupportedScript
                            },
                        )?,
                        InputSource::Global(key) if !stringify => self.inputs.supported_script_global(key)?,
                        _ => return None,
                    }
                };
                // Invalid inputs bail out of fill_context before invoking the host.
                self.arena.data(slot)
            }
            ("filter-==" | "filter-type-==", Boolean) => {
                let field = if name == "filter-==" { prop(&args[0])? } else { InputField::Geometry };
                let i = self.inputs.field(field)?;
                self.equal_value(self.arena.tag(i), self.arena.data(i), literal(args.last()?)?)?
            }
            ("filter-in-small" | "filter-in-large" | "filter-type-in", Boolean) => {
                let i =
                    self.inputs.field(if name == "filter-type-in" { InputField::Geometry } else { prop(&args[0])? })?;
                let Value::Array(v) = literal(args.last()?)? else { return None };
                self.membership(self.arena.tag(i), self.arena.data(i), v)?
            }
            (
                "filter-<" | "filter-<=" | "filter->" | "filter->=" | "filter-id-<" | "filter-id-<=" | "filter-id->"
                | "filter-id->=",
                Boolean,
            ) => {
                let id = name.starts_with("filter-id-");
                let op = match name.strip_prefix(if id { "filter-id-" } else { "filter-" })? {
                    "<" => CmpOp::Lt,
                    "<=" => CmpOp::Le,
                    ">" => CmpOp::Gt,
                    _ => CmpOp::Ge,
                };
                match literal(args.last()?)? {
                    Value::Number(n) => {
                        let i = if id { self.inputs.id()? } else { self.inputs.field(prop(&args[0])?)? };
                        self.arena.branch(
                            self.arena.test(i, NUM),
                            self.arena.cmp(op, self.arena.data(i), self.arena.lit(*n)),
                            self.arena.lit(0.),
                        )
                    }
                    // Legacy filters reject values of any other type without an error.
                    Value::String(s) if !id => {
                        let InputField::Property(key) = prop(&args[0])? else { return None };
                        self.string_order(op, key, s, Some(0.))?
                    }
                    _ => return None,
                }
            }
            _ => return None,
        })
    }
}
