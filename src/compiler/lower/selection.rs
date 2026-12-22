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
                strings.truncate(existing);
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

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn lookup_table(&mut self, cases: &Cases, outputs: Vec<f64>, fallback: f64) -> Option<MatchLookup> {
        let (keys, outputs) = match cases {
            Cases::Numbers(labels) => (LookupKeys::Numbers(labels.clone()), outputs.into_boxed_slice()),
            Cases::Strings(labels) => {
                if labels.len() > MAX_STRING_IDS {
                    return None;
                }
                (LookupKeys::StringIds, self.string_outputs(labels, &outputs, fallback)?)
            }
        };
        Some(MatchLookup { keys, outputs, fallback })
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(in crate::compiler) fn dispatch_match(
        &mut self,
        (ty, value): (NodeId, NodeId),
        cases: &Cases,
        outputs: &[NodeId],
        fallback: NodeId,
    ) -> Option<NodeId> {
        if cases.len() >= 8
            && let Some(fb) = self.arena.constant(fallback)
            && let Some(vals) = outputs.iter().map(|&id| self.arena.constant(id)).collect::<Option<Vec<_>>>()
            && let Some(table) = self.lookup_table(cases, vals, fb)
        {
            return Some(self.lookup(ty, value, table));
        }
        if cases.len() >= 16 {
            if outputs.len() == 1
                && let Some(table) = self.lookup_table(cases, alloc::vec![1.], 0.)
            {
                let hit = self.lookup(ty, value, table);
                return Some(self.arena.branch(hit, outputs[0], fallback));
            }
            if outputs.len() <= 16 {
                let indices: Vec<f64> = (0..outputs.len()).map(|j| j as f64).collect();
                if let Some(table) = self.lookup_table(cases, indices, outputs.len() as f64) {
                    let arm = self.lookup(ty, value, table);
                    let local = self.arena.push(Op::Local);
                    let mut body = fallback;
                    for (j, &out) in outputs.iter().enumerate().rev() {
                        body = self.arena.branch(self.arena.cmp(CmpOp::Eq, local, self.arena.lit(j as f64)), out, body);
                    }
                    return Some(self.arena.push(Op::Bind { value: arm, local, body }));
                }
            }
        }
        if cases.len() <= MAX_INLINE_ITEMS {
            return Some(self.select_match((ty, value), cases, outputs, fallback));
        }
        None
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(in crate::compiler) fn dispatch_arm_index(
        &mut self,
        arm: NodeId,
        outputs: &[NodeId],
        fallback: NodeId,
    ) -> Option<NodeId> {
        if let Some(idx) = self.arena.constant(arm) {
            return Some(outputs.get(idx as usize).copied().unwrap_or(fallback));
        }
        if outputs.len() == 1 {
            return Some(self.arena.branch(self.arena.cmp(CmpOp::Eq, arm, self.arena.lit(0.)), outputs[0], fallback));
        }
        if outputs.len() > 16 {
            return None;
        }
        let local = self.arena.push(Op::Local);
        let mut body = fallback;
        for (j, &out) in outputs.iter().enumerate().rev() {
            body = self.arena.branch(self.arena.cmp(CmpOp::Eq, local, self.arena.lit(j as f64)), out, body);
        }
        Some(self.arena.push(Op::Bind { value: arm, local, body }))
    }

    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(in crate::compiler) fn match_arm(&mut self, input: &Expr, cases: &Cases, arm_count: usize) -> Option<NodeId> {
        self.inputs.count_node()?;
        let input = unwrapped(input)?;
        let bound = self.state.map(Arc::as_ref);
        if let Some(v) = fixed(input, bound) {
            let selected = match (cases, v) {
                (Cases::Numbers(_), Value::Number(n)) => cases.number(*n),
                (Cases::Strings(_), Value::String(s)) => cases.string(s),
                _ => None,
            };
            return Some(self.arena.lit(selected.unwrap_or(arm_count) as f64));
        }
        match &input.node {
            Node::Case { branches, otherwise } if branches.len() <= 16 => {
                let prev = self.conditional;
                self.conditional = true;
                let mut r = self.match_arm(otherwise, cases, arm_count);
                for (j, (c, arm)) in branches.iter().enumerate().rev() {
                    let Some(rest) = r else { break };
                    let cond = if j == 0 {
                        self.conditional = prev;
                        let out = self.lower(c, Boolean);
                        self.conditional = true;
                        out
                    } else {
                        self.lower(c, Boolean)
                    };
                    let idx = cond.and_then(|cond| Some((cond, self.match_arm(arm, cases, arm_count)?)));
                    r = idx.map(|(cond, idx)| self.arena.branch(cond, idx, rest));
                }
                self.conditional = prev;
                r
            }
            Node::Match { input: inner, cases: inner_cases, outputs, otherwise } if outputs.len() <= 32 => {
                let prev = self.conditional;
                self.conditional = true;
                let fb = self.match_arm(otherwise, cases, arm_count);
                let mapped = fb.and_then(|fb| {
                    let vals =
                        outputs.iter().map(|out| self.match_arm(out, cases, arm_count)).collect::<Option<Vec<_>>>()?;
                    Some((fb, vals))
                });
                self.conditional = prev;
                let (fb, mapped) = mapped?;
                if let Some(sel) = self.match_input(inner, inner_cases) {
                    self.dispatch_match(sel, inner_cases, &mapped, fb)
                } else {
                    let inner_arm = self.match_arm(inner, inner_cases, outputs.len())?;
                    self.dispatch_arm_index(inner_arm, &mapped, fb)
                }
            }
            _ => {
                let sel = self.match_input(input, cases)?;
                let arm_ids: Vec<NodeId> = (0..arm_count).map(|j| self.arena.lit(j as f64)).collect();
                let fb = self.arena.lit(arm_count as f64);
                self.dispatch_match(sel, cases, &arm_ids, fb)
            }
        }
    }

    pub(super) fn selection(&mut self, e: &Expr, k: ResultKind, on_error: Option<bool>) -> Option<NodeId> {
        Some(match &e.node {
            // Even a single unavailable image can turn into its requested name.
            Node::Coalesce(args) if k != Image && args.len() <= 64 => {
                let (last, first) = args.split_last()?;
                self.on_error = on_error;
                let mut r = if first.is_empty() { self.lower(last, k)? } else { self.lower_conditional(last, k)? };
                for a in first.iter().rev() {
                    let (ty, value) = self.read(get(a)?)?;
                    let is_null = self.arena.cmp(CmpOp::Le, ty, self.arena.lit(NULL));
                    let present = match on_error {
                        Some(val) => self.arena.branch(
                            self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(check_kind(k)?)),
                            value,
                            self.arena.lit(flag(val)),
                        ),
                        None => self.arena.guard(self.arena.cmp(CmpOp::Eq, ty, self.arena.lit(check_kind(k)?)), value),
                    };
                    r = self.arena.branch(is_null, r, present);
                }
                r
            }
            Node::Case { branches, otherwise } => {
                self.on_error = on_error;
                let mut r = self.lower_conditional(otherwise, k)?;
                for (j, (c, v)) in branches.iter().enumerate().rev() {
                    let cond = if j == 0 { self.lower(c, Boolean)? } else { self.lower_conditional(c, Boolean)? };
                    self.on_error = on_error;
                    let val = self.lower_conditional(v, k)?;
                    r = self.arena.branch(cond, val, r);
                }
                r
            }
            Node::Match { input, cases, outputs, otherwise } => {
                if let Some((ty, value)) = self.match_input(input, cases) {
                    // Numeric lookups reuse the parser's sorted labels. Only
                    // string lookups need space in the program's dense ID table.
                    if matches!(cases, Cases::Strings(labels) if labels.len() > MAX_STRING_IDS) {
                        return None;
                    }
                    if cases.len() >= 8
                        && literal(otherwise).is_some()
                        && outputs.iter().all(|v| literal(v).is_some())
                        && let Some(fb) = self.encode_constant(k, literal(otherwise)?)
                        && let Some(vals) = outputs
                            .iter()
                            .map(|output| self.encode_constant(k, literal(output)?))
                            .collect::<Option<Vec<_>>>()
                        && let Some(table) = self.lookup_table(cases, vals, fb)
                    {
                        return Some(self.lookup(ty, value, table));
                    }
                    if cases.len() > MAX_INLINE_ITEMS && outputs.len() > 16 {
                        return None;
                    }
                    self.on_error = on_error;
                    let fallback = self.lower_conditional(otherwise, k)?;
                    let mut lowered = Vec::with_capacity(outputs.len());
                    for v in outputs {
                        self.on_error = on_error;
                        lowered.push(self.lower_conditional(v, k)?);
                    }
                    self.dispatch_match((ty, value), cases, &lowered, fallback)?
                } else {
                    if outputs.len() > 16 {
                        return None;
                    }
                    let arm = self.match_arm(input, cases, outputs.len())?;
                    self.on_error = on_error;
                    let fallback = self.lower_conditional(otherwise, k)?;
                    let mut lowered = Vec::with_capacity(outputs.len());
                    for v in outputs {
                        self.on_error = on_error;
                        lowered.push(self.lower_conditional(v, k)?);
                    }
                    self.dispatch_arm_index(arm, &lowered, fallback)?
                }
            }
            _ => return None,
        })
    }
}
