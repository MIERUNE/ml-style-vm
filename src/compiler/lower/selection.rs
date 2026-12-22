use super::*;
use alloc::boxed::Box;
use alloc::vec::Vec;

impl Lowering<'_> {
    // A match tests the type of the first non-null value. A wrong type
    // selects "otherwise" rather than advancing to the next coalesce input.
    pub(in crate::compiler) fn match_input(&mut self, input: &Expr, cases: &Cases) -> Option<(NodeId, NodeId)> {
        let input = unwrapped(input)?;
        // Read a scalar as text for to-string. An assertion must still
        // fail on other types, even if a fallback arm exists.
        if input.ty == Type::String
            && let Node::Coercion { args, .. } | Node::Assertion { args, .. } = &input.node
            && let [arg] = args.as_slice()
        {
            if matches!(input.node, Node::Coercion { .. })
                && let Some(InputSource::Field(InputField::Property(key))) = get(arg)
            {
                return Some((
                    self.arena.lit(STR),
                    self.arena.data(self.inputs.transform(key, InputTransform::Stringify)?),
                ));
            }
            let (ty, x) = self.read(get(arg)?)?;
            return Some((
                self.arena.guard(self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(STR)), self.arena.lit(STR)),
                x,
            ));
        }
        let Node::Coalesce(args) = &input.node else {
            return self.read(get(input)?);
        };
        let (last, rest) = args.split_last()?;
        if args.len() > 64 {
            return None;
        }
        let (mut ty, mut value) = if let Some(v) = literal(last) {
            let selected = match v {
                Value::Number(n) => cases.number(*n),
                Value::String(s) => cases.string(s),
                _ => None,
            };
            // A missing field and an unmatched default select the same arm.
            if selected.is_none()
                && let [first] = rest
            {
                return self.read(get(first)?);
            }
            let [t, x] = encode(v.into(), |s| self.inputs.string(s))?;
            (self.arena.lit(t), self.arena.lit(x))
        } else {
            self.read(get(last)?)?
        };
        for arg in rest.iter().rev() {
            let (t, x) = self.read(get(arg)?)?;
            let absent = self.arena.cmp(CmpOp::Le, t, self.arena.lit(NULL));
            ty = self.arena.branch(absent, ty, t);
            value = self.arena.branch(absent, value, x);
        }
        Some((ty, value))
    }

    pub(in crate::compiler) fn select_match(
        &mut self,
        (ty, value): (NodeId, NodeId),
        cases: &Cases,
        outputs: &[NodeId],
        fallback: NodeId,
    ) -> NodeId {
        let (labels, expected): (Vec<_>, _) = match cases {
            Cases::Numbers(c) => (c.iter().map(|&(n, j)| (n, j)).collect(), NUM),
            Cases::Strings(c) => (c.iter().map(|(s, j)| (self.inputs.string(s), *j)).collect(), STR),
        };
        let fallback_non_const = self.arena.constant(fallback).is_none();
        let has_shared_non_const = outputs.iter().enumerate().any(|(j, &out)| {
            self.arena.constant(out).is_none() && labels.iter().filter(|&&(_, arm)| arm as usize == j).count() > 1
        });
        let simple_ty = matches!(self.arena.nodes()[ty], Op::Load(..) | Op::Const(_));
        // Group labels per arm so multi-label non-constant arms and non-constant
        // fallbacks are emitted once instead of once per label.
        if has_shared_non_const || (fallback_non_const && (outputs.len() == 1 || simple_ty)) {
            let gate_each = fallback_non_const && (outputs.len() == 1 || simple_ty);
            let mut r = fallback;
            for (j, &out) in outputs.iter().enumerate().rev() {
                let mut found = None;
                for &(x, arm) in labels.iter().rev() {
                    if arm as usize == j {
                        let eq = self.arena.cmp(CmpOp::Eq, value, self.arena.lit(x));
                        found = Some(match found {
                            None => eq,
                            Some(rest) => self.arena.branch(eq, self.arena.lit(1.), rest),
                        });
                    }
                }
                if let Some(cond) = found {
                    let test = if gate_each {
                        self.arena.branch(
                            self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(expected)),
                            cond,
                            self.arena.lit(0.),
                        )
                    } else {
                        cond
                    };
                    r = self.arena.branch(test, out, r);
                }
            }
            return if gate_each {
                r
            } else {
                self.arena.branch(self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(expected)), r, fallback)
            };
        }
        let mut r = fallback;
        for (x, j) in labels {
            r = self.arena.branch(self.arena.cmp(CmpOp::Eq, value, self.arena.lit(x)), outputs[j as usize], r);
        }
        self.arena.branch(self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(expected)), r, fallback)
    }

    fn lookup(&self, ty: NodeId, value: NodeId, table: MatchLookup) -> NodeId {
        let expected = match table.keys {
            LookupKeys::StringIds => STR,
            LookupKeys::Numbers(_) => NUM,
        };
        let fallback = self.arena.lit(table.fallback);
        self.arena.branch(
            self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(expected)),
            self.arena.push(Op::Lookup(value, Arc::new(table))),
            fallback,
        )
    }

    // Short lists are cheap to scan. For large arrays the tree already
    // has a hash index, so avoid building another dictionary here.
    pub(super) fn string_array_lookup(
        &mut self,
        ty: NodeId,
        value: NodeId,
        items: &[Value],
        kind: ResultKind,
    ) -> Option<NodeId> {
        // Membership expands into a type check and a comparison per item.
        // Switch to the bounded ID table earlier than for index-of.
        if !(8..=MAX_INLINE_ITEMS).contains(&items.len())
            || (kind != Boolean && items.len() < 16)
            || self.inputs.strings.len() + items.len() > MAX_STRING_IDS
            || !items.iter().all(|v| matches!(v, Value::String(_)))
        {
            return None;
        }
        let fallback = if kind == Boolean { 0. } else { -1. };
        let mut outputs = Vec::with_capacity(items.len());
        // Walk backwards so index-of keeps the first occurrence.
        for (i, item) in items.iter().enumerate().rev() {
            let Value::String(label) = item else { unreachable!() };
            let id = self.inputs.string(label) as usize;
            if id >= outputs.len() {
                outputs.resize(id + 1, fallback);
            }
            outputs[id] = if kind == Boolean { 1. } else { i as f64 };
        }
        let table = MatchLookup { keys: LookupKeys::StringIds, outputs: outputs.into_boxed_slice(), fallback };
        Some(self.lookup(ty, value, table))
    }

    fn string_outputs(&mut self, labels: &[(Box<str>, u32)], outputs: &[f64], fallback: f64) -> Option<Box<[f64]>> {
        let strings = &mut self.inputs.strings;
        let existing = strings.len();
        let mut by_id = Vec::with_capacity(labels.len());
        // Labels in a match are unique. Only earlier expressions and the
        // match input can have reserved IDs, so skip the newly appended tail.
        for (label, arm) in labels {
            let id = strings[..existing].iter().position(|s| **s == **label).unwrap_or(strings.len());
            if id >= MAX_STRING_IDS {
                return None;
            }
            if id == strings.len() {
                strings.push(Arc::from(&**label));
            }
            if id >= by_id.len() {
                by_id.resize(id + 1, fallback);
            }
            by_id[id] = outputs[*arm as usize];
        }
        Some(by_id.into_boxed_slice())
    }

    pub(super) fn selection(&mut self, e: &Expr, k: ResultKind) -> Option<NodeId> {
        Some(match &e.node {
            // Even a single unavailable image can turn into its requested name.
            Node::Coalesce(args) if k != Image && args.len() <= 64 => {
                let (last, first) = args.split_last()?;
                let mut r = if first.is_empty() { self.lower(last, k)? } else { self.lower_conditional(last, k)? };
                for a in first.iter().rev() {
                    let (ty, value) = self.read(get(a)?)?;
                    let is_null = self.arena.cmp(CmpOp::Le, ty, self.arena.lit(NULL));
                    r = self.arena.branch(
                        is_null,
                        r,
                        self.arena.guard(self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(check_kind(k)?)), value),
                    );
                }
                r
            }
            Node::Case { branches, otherwise } => {
                let mut r = self.lower_conditional(otherwise, k)?;
                for (j, (c, v)) in branches.iter().enumerate().rev() {
                    let cond = if j == 0 { self.lower(c, Boolean)? } else { self.lower_conditional(c, Boolean)? };
                    r = self.arena.branch(cond, self.lower_conditional(v, k)?, r);
                }
                r
            }
            Node::Match { input, cases, outputs, otherwise } => {
                let (ty, value) = self.match_input(input, cases)?;
                // Numeric lookups reuse the parser's sorted labels. Only
                // string lookups need space in the program's dense ID table.
                let use_lookup = cases.len() >= 8
                    && (matches!(cases, Cases::Numbers(_))
                        || self.inputs.strings.len() + cases.len() <= MAX_STRING_IDS)
                    && literal(otherwise).is_some()
                    && outputs.iter().all(|v| literal(v).is_some());
                if cases.len() <= MAX_INLINE_ITEMS && !use_lookup {
                    let fallback = self.lower_conditional(otherwise, k)?;
                    let outputs = outputs.iter().map(|v| self.lower_conditional(v, k)).collect::<Option<Vec<_>>>()?;
                    return Some(self.select_match((ty, value), cases, &outputs, fallback));
                }
                if matches!(cases, Cases::Strings(labels) if labels.len() > MAX_STRING_IDS) {
                    return None;
                }
                let fallback = self.encode_constant(k, literal(otherwise)?)?;
                let outputs = outputs
                    .iter()
                    .map(|output| self.encode_constant(k, literal(output)?))
                    .collect::<Option<Box<[_]>>>()?;
                let (keys, outputs) = match cases {
                    Cases::Numbers(labels) => (LookupKeys::Numbers(labels.clone()), outputs),
                    Cases::Strings(labels) => (LookupKeys::StringIds, self.string_outputs(labels, &outputs, fallback)?),
                };
                self.lookup(ty, value, MatchLookup { keys, outputs, fallback })
            }
            _ => return None,
        })
    }
}
