//! Translate checked expressions to scalar operations and runtime guards.
use super::*;

mod comparison;
mod compound;
mod conversion;
mod curve;
mod selection;

pub(super) fn literal(e: &Expr) -> Option<&Value> {
    if let Node::Literal(v) = &e.node { Some(v) } else { None }
}
fn prop(e: &Expr) -> Option<InputField> {
    let Value::String(s) = literal(e)? else { return None };
    Some(InputField::Property(s.clone()))
}
pub(super) fn unwrapped(mut e: &Expr) -> Option<&Expr> {
    for _ in 0..64 {
        match &e.node {
            Node::Var { bound, .. } => e = bound,
            Node::Let { result, .. } => e = result,
            _ => return Some(e),
        }
    }
    None
}
// Both the compiler and the reuse check must select the same arm at a stop.
pub(super) fn zoom_step(e: &Expr, zoom: f64) -> Option<(&Expr, core::ops::Range<f64>)> {
    let Node::Step { input, labels, outputs, .. } = &e.node else { return None };
    if unwrapped(input)?.compound_name() != Some("zoom") {
        return None;
    }
    let i = labels.partition_point(|&stop| stop <= zoom).saturating_sub(1);
    let end = labels.get(i + 1).copied().unwrap_or(f64::INFINITY);
    Some((&outputs[i], labels[i]..end))
}

pub(super) fn get(e: &Expr) -> Option<InputSource<'_>> {
    match &unwrapped(e)?.node {
        Node::Compound { name, args, .. } if *name == "get" && args.len() == 1 => {
            prop(&args[0]).map(InputSource::Field)
        }
        Node::Compound { name, .. } if *name == "geometry-type" => Some(InputSource::Field(InputField::Geometry)),
        Node::Compound { name: "id", .. } => Some(InputSource::Id),
        Node::GlobalState(key) => Some(InputSource::Global(key)),
        Node::Compound { name: "feature-state", args, .. } if args.len() == 1 => match &args[0].node {
            Node::Literal(Value::String(key)) => Some(InputSource::State(key)),
            _ => None,
        },
        _ => None,
    }
}
pub(super) fn fixed<'a>(e: &'a Expr, state: Option<&'a Object>) -> Option<&'a Value> {
    match &unwrapped(e)?.node {
        Node::GlobalState(key) => Some(state?.get(key.as_str()).unwrap_or(&Value::Null)),
        _ => literal(e),
    }
}
// A fused program shares one schema, but each expression can bind a different
// global state. Keep the binding local to this traversal.
pub(super) struct Lowering<'a> {
    pub(super) arena: &'a Arena,
    pub(super) inputs: &'a mut InputLayout,
    pub(super) state: Option<&'a Arc<Object>>,
    // The value that an evaluation error at this node must produce when it
    // determines the result of the entire predicate.
    pub(super) on_error: Option<bool>,
    // Direct zoom steps can be specialized over an entire interval.
    pub(super) filter_zoom: Option<f64>,
    // Only set for programs guarded by an exact zoom check.
    pub(super) zoom: Option<f64>,
    // True inside any branch that may be skipped at runtime, so eager
    // host callbacks (such as `is-supported-script`) do not run speculatively.
    pub(super) conditional: bool,
}

impl InputLayout {
    pub(super) fn count_node(&mut self) -> Option<()> {
        self.nodes += 1;
        if self.nodes > 256 {
            #[cfg(feature = "internal-filter-profile")]
            diagnostics::reject(diagnostics::Fallback::NodeLimit);
            return None;
        }
        Some(())
    }
}

impl Lowering<'_> {
    // A bound global is a constant pair in the same representation as a frame
    // slot. Unbound expressions read the current context on every evaluation.
    fn read(&mut self, input: InputSource<'_>) -> Option<(NodeId, NodeId)> {
        let i = match input {
            InputSource::Id => self.inputs.id()?,
            InputSource::Field(field) => self.inputs.field(field)?,
            InputSource::Global(key) => {
                if let Some(state) = self.state {
                    self.inputs.uses_globals = true;
                    let value = state.get(key).unwrap_or(&Value::Null);
                    let [ty, x] = encode(value.into(), |s| self.inputs.string(s))?;
                    return Some((self.arena.lit(ty), self.arena.lit(x)));
                }
                self.inputs.global(key, None)?
            }
            InputSource::State(key) => self.inputs.state(key)?,
        };
        Some((self.arena.tag(i), self.arena.data(i)))
    }

    fn encode_constant(&mut self, k: ResultKind, v: &Value) -> Option<f64> {
        match (k, v) {
            (Number, Value::Number(x)) => Some(*x),
            (Boolean, Value::Bool(b)) => Some(flag(*b)),
            (Choice, Value::Color(_) | Value::String(_) | Value::Array(_) | Value::NumberArray(_))
            | (Image, Value::ResolvedImage(_) | Value::Null) => {
                self.inputs.literals.push(v.clone());
                Some((self.inputs.literals.len() - 1) as f64)
            }
            _ => None,
        }
    }
    pub(super) fn constant(&mut self, k: ResultKind, v: &Value) -> Option<NodeId> {
        self.encode_constant(k, v).map(|x| self.arena.lit(x))
    }
    pub(super) fn lower_conditional(&mut self, e: &Expr, k: ResultKind) -> Option<NodeId> {
        let prev = self.conditional;
        self.conditional = true;
        let out = self.lower(e, k);
        self.conditional = prev;
        out
    }
    #[inline(always)]
    pub(super) fn lower(&mut self, e: &Expr, k: ResultKind) -> Option<NodeId> {
        let value = self.lower_node(e, k);
        #[cfg(feature = "internal-filter-profile")]
        if value.is_none() {
            diagnostics::reject(diagnostics::unsupported(e));
        }
        value
    }

    fn lower_node(&mut self, e: &Expr, k: ResultKind) -> Option<NodeId> {
        // Only the boolean connectives pass this on to their operands.
        let on_error = self.on_error.take();
        self.inputs.count_node()?;
        if let Some(zoom) = self.filter_zoom.or(self.zoom)
            && let Some((selected, _)) = zoom_step(e, zoom)
        {
            self.on_error = on_error;
            return self.lower(selected, k);
        }
        if let Some(field) = get(e) {
            let (ty, value) = self.read(field)?;
            return Some(self.arena.guard(self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(check_kind(k)?)), value));
        }
        Some(match &e.node {
            Node::Literal(v) => self.constant(k, v)?,
            // An explicit image reads availability after selection.
            Node::Image(name) if k == Image && name.ty == Type::String => self.lower(name, Choice)?,
            Node::Var { bound, .. } => self.lower(bound, k)?,
            Node::Let { result, .. } => {
                if k == Choice
                    && e.ty == Type::Color
                    && let Some(id) = self.alpha_color(e)
                {
                    return Some(id);
                }
                self.lower(result, k)?
            }
            Node::Coercion { .. } | Node::Assertion { .. } => self.conversion(e, k)?,
            Node::Length { input, .. } if k == Number => {
                let InputSource::Field(InputField::Property(key)) = get(input)? else { return None };
                self.arena.data(self.inputs.transform(key, InputTransform::Length)?)
            }
            Node::IndexOf { needle, haystack, from: None, index, .. } if k == Number => {
                let Value::Array(items) = literal(haystack)? else { return None };
                // Mixed literal arrays have no hash index even when large.
                if items.len() > MAX_INLINE_ITEMS {
                    return None;
                }
                let (ty, x) = self.read(get(needle)?)?;
                let result = if let Some(lookup) = self.string_array_lookup(ty, x, items, Number) {
                    lookup
                } else {
                    if index.is_some() {
                        return None;
                    }
                    // Reverse construction keeps the first position for duplicates.
                    let mut result = self.arena.lit(-1.);
                    for (i, item) in items.iter().enumerate().rev() {
                        result = self.arena.branch(self.equal_value(ty, x, item)?, self.arena.lit(i as f64), result);
                    }
                    result
                };
                self.arena.guard(self.arena.cmp(CmpOp::Le, ty, self.arena.lit(STR)), result)
            }
            Node::In { needle, haystack, .. } if k == Boolean => {
                let Value::Array(items) = literal(haystack)? else { return None };
                if let Some(result) = self.typeof_in(needle, items) {
                    return Some(result);
                }
                let (ty, x) = self.read(get(needle)?)?;
                let result = self.membership(ty, x, items)?;
                // An object or array needle is an error even for an empty list.
                self.arena.guard(self.arena.cmp(CmpOp::Le, ty, self.arena.lit(STR)), result)
            }
            Node::Coalesce(_) | Node::Case { .. } | Node::Match { .. } => self.selection(e, k, on_error)?,
            Node::Comparison { op, lhs, rhs, collator: None, .. } if k == Boolean => {
                self.comparison(*op, lhs, rhs, on_error)?
            }
            Node::Step { .. } | Node::Interpolate(_) => self.curve(e, k)?,
            Node::Compound { name, args, .. } => self.compound(name, args, k, on_error)?,
            _ => return None,
        })
    }
}
