//! Scalar operations shared by lowering, optimization and bytecode emission.
use super::*;
use alloc::boxed::Box;
use alloc::vec::Vec;

#[inline]
pub(super) fn compare(op: CmpOp, x: f64, y: f64) -> bool {
    match op {
        CmpOp::Eq => x == y,
        CmpOp::Ne => x != y,
        CmpOp::Lt => x < y,
        CmpOp::Gt => x > y,
        CmpOp::Le => x <= y,
        CmpOp::Ge => x >= y,
    }
}

pub(super) fn flag(b: bool) -> f64 {
    if b { 1. } else { 0. }
}

// Booleans use numeric flags and choices use indices into the literal pool.
// A guard can trigger tree evaluation only on an executed path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum ResultKind {
    Number,
    Boolean,
    Choice,
    Image,
}
pub(super) use ResultKind::{Boolean, Choice, Image, Number};
// IDs belong to one lowering pass. Bytecode never retains them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct NodeId(u32);
impl core::ops::Index<NodeId> for [Op] {
    type Output = Op;
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    fn index(&self, id: NodeId) -> &Op {
        &self[id.0 as usize]
    }
}

// Builders take a shared reference so nested operations can be emitted
// inside out. No borrow survives an insertion. Keep the small builders
// out of line on wasm to limit duplicated checks in lowering.
#[derive(Default)]
pub(super) struct Arena(core::cell::RefCell<Vec<Op>>, core::cell::RefCell<Vec<(NodeId, usize)>>);
impl Arena {
    pub(super) fn into_nodes(self) -> Vec<Op> {
        self.0.into_inner()
    }
    pub(super) fn checkpoint(&self) -> (usize, usize) {
        (self.0.borrow().len(), self.1.borrow().len())
    }
    pub(super) fn rollback(&self, (nodes_len, thresholds_len): (usize, usize)) {
        self.0.borrow_mut().truncate(nodes_len);
        self.1.borrow_mut().truncate(thresholds_len);
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn nodes(&self) -> core::cell::Ref<'_, [Op]> {
        core::cell::Ref::map(self.0.borrow(), Vec::as_slice)
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn push(&self, op: Op) -> NodeId {
        let mut nodes = self.0.borrow_mut();
        let id = NodeId(u32::try_from(nodes.len()).expect("IR exceeds four billion nodes"));
        nodes.push(op);
        id
    }
    // The constant `2 * index + 1` against which a string rank is compared. Lowering
    // registers it so that inserting an earlier literal can keep it current.
    pub(super) fn threshold(&self, index: usize) -> NodeId {
        let id = self.lit((2 * index + 1) as f64);
        self.1.borrow_mut().push((id, index));
        id
    }
    // A literal was inserted at `at`. Later literals move up one position.
    pub(super) fn shift_thresholds(&self, at: usize) {
        let mut nodes = self.0.borrow_mut();
        for (id, index) in self.1.borrow_mut().iter_mut() {
            if *index >= at {
                *index += 1;
                nodes[id.0 as usize] = Op::Const((2 * *index + 1) as f64);
            }
        }
    }
    pub(super) fn same(&self, a: NodeId, b: NodeId) -> bool {
        let nodes = self.nodes();
        same(&nodes, &nodes[a], &nodes[b])
    }
    pub(super) fn budget(&self, id: NodeId, left: &mut usize) -> Option<()> {
        let nodes = self.nodes();
        nodes[id].budget(&nodes, left)
    }
}
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Bin {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Pow,
    Min,
    Max,
    Compare(CmpOp),
}
impl Bin {
    #[inline]
    pub(super) fn apply(self, a: f64, b: f64) -> f64 {
        match self {
            Bin::Add => a + b,
            Bin::Sub => a - b,
            Bin::Mul => a * b,
            Bin::Div => a / b,
            Bin::Rem => a % b,
            Bin::Pow => crate::value::number::js_pow(a, b),
            Bin::Min => crate::value::number::js_min(a, b),
            Bin::Max => crate::value::number::js_max(a, b),
            Bin::Compare(op) => flag(compare(op, a, b)),
        }
    }
}

#[derive(Debug)]
pub(super) enum Op {
    // Each binding has a distinct Local node. The emitters use its identity,
    // never structural equality, to find the saved value.
    Bind { value: NodeId, local: NodeId, body: NodeId },
    Local,
    Const(f64),
    Load(usize, usize),
    Truthy { slot: usize, empty: f64 },
    Lookup(NodeId, Arc<MatchLookup>),
    Binary(Bin, NodeId, NodeId),
    Lerp { from: NodeId, factor: NodeId, to: NodeId },
    Unary(Unary, NodeId),
    If(NodeId, NodeId, NodeId),
    Guard(NodeId, NodeId),
}
#[derive(Debug)]
pub(super) enum LookupKeys {
    Numbers(Arc<[(f64, u32)]>),
    // Program-local string IDs directly index the encoded outputs.
    StringIds,
}

#[derive(Debug)]
pub(super) struct MatchLookup {
    pub(super) keys: LookupKeys,
    // Encoded VM values. Color and string choices index the program's literals.
    pub(super) outputs: Box<[f64]>,
    pub(super) fallback: f64,
}

impl MatchLookup {
    #[cfg(any(debug_assertions, test, feature = "internal-verify-vm", feature = "archive"))]
    pub(super) fn is_valid(&self) -> bool {
        match &self.keys {
            LookupKeys::Numbers(cases) => crate::expr::Cases::valid_numbers(cases, self.outputs.len()),
            LookupKeys::StringIds => self.outputs.len() <= super::MAX_STRING_IDS,
        }
    }

    pub(super) fn get(&self, number: f64) -> f64 {
        match &self.keys {
            LookupKeys::Numbers(cases) => {
                crate::expr::number_case(cases, number).map_or(self.fallback, |i| self.outputs[i])
            }
            // Unknown strings have ID -1, which would saturate to zero as usize.
            LookupKeys::StringIds if number >= 0. => {
                self.outputs.get(number as usize).copied().unwrap_or(self.fallback)
            }
            LookupKeys::StringIds => self.fallback,
        }
    }

    pub(super) fn same(&self, other: &Self) -> bool {
        let same_keys = match (&self.keys, &other.keys) {
            (LookupKeys::Numbers(a), LookupKeys::Numbers(b)) => Arc::ptr_eq(a, b),
            (LookupKeys::StringIds, LookupKeys::StringIds) => true,
            _ => false,
        };
        same_keys
            && self.fallback.to_bits() == other.fallback.to_bits()
            && self.outputs.iter().map(|v| v.to_bits()).eq(other.outputs.iter().map(|v| v.to_bits()))
    }
}

// String IDs are local to the program. An unknown string is nonempty because
// the compiler always registers the empty string for this operation.
pub(super) fn truthy([ty, value]: [f64; 2], empty: f64) -> bool {
    match ty {
        STR => value != empty,
        OTHER => true,
        NUM | BOOL => value != 0.0 && !value.is_nan(),
        _ => false,
    }
}

// IR equality assumes a shared input schema and compares float bits to preserve the sign of zero.
pub(super) fn same(nodes: &[Op], a: &Op, b: &Op) -> bool {
    match (a, b) {
        (Op::Const(x), Op::Const(y)) => x.to_bits() == y.to_bits(),
        (Op::Load(i, j), Op::Load(k, l)) => (i, j) == (k, l),
        (Op::Truthy { slot: i, empty: a }, Op::Truthy { slot: j, empty: b }) => i == j && a == b,
        (Op::Lookup(a, x), Op::Lookup(b, y)) => x.same(y) && same(nodes, &nodes[*a], &nodes[*b]),
        (Op::Binary(x, l, r), Op::Binary(y, u, v)) => {
            x == y && same(nodes, &nodes[*l], &nodes[*u]) && same(nodes, &nodes[*r], &nodes[*v])
        }
        (Op::Unary(u, x), Op::Unary(v, y)) => u == v && same(nodes, &nodes[*x], &nodes[*y]),
        (Op::If(x, l, r), Op::If(y, u, v))
        | (Op::Lerp { from: x, factor: l, to: r }, Op::Lerp { from: y, factor: u, to: v }) => {
            same(nodes, &nodes[*x], &nodes[*y])
                && same(nodes, &nodes[*l], &nodes[*u])
                && same(nodes, &nodes[*r], &nodes[*v])
        }
        (Op::Guard(l, r), Op::Guard(u, v)) => {
            same(nodes, &nodes[*l], &nodes[*u]) && same(nodes, &nodes[*r], &nodes[*v])
        }
        _ => false,
    }
}

impl Arena {
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn lit(&self, x: f64) -> NodeId {
        self.push(Op::Const(x))
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn tag(&self, i: usize) -> NodeId {
        self.push(Op::Load(i, 0))
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn data(&self, i: usize) -> NodeId {
        self.push(Op::Load(i, 1))
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn bin(&self, op: Bin, x: NodeId, y: NodeId) -> NodeId {
        self.push(Op::Binary(op, x, y))
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn cmp(&self, op: CmpOp, x: NodeId, y: NodeId) -> NodeId {
        if let (Some(a), Some(b)) = (self.constant(x), self.constant(y)) {
            return self.lit(flag(compare(op, a, b)));
        }
        self.bin(Bin::Compare(op), x, y)
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn constant(&self, id: NodeId) -> Option<f64> {
        match self.nodes()[id] {
            Op::Const(v) => Some(v),
            _ => None,
        }
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn test(&self, i: usize, t: f64) -> NodeId {
        self.cmp(CmpOp::Eq, self.tag(i), self.lit(t))
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn branch(&self, cond: NodeId, a: NodeId, b: NodeId) -> NodeId {
        if let Some(v) = self.constant(cond) {
            return if v != 0. { a } else { b };
        }
        self.push(Op::If(cond, a, b))
    }
    #[cfg_attr(target_arch = "wasm32", inline(never))]
    pub(super) fn guard(&self, cond: NodeId, v: NodeId) -> NodeId {
        if self.constant(cond) == Some(1.) {
            return v;
        }
        self.push(Op::Guard(cond, v))
    }
}
pub(super) fn check_kind(k: ResultKind) -> Option<f64> {
    match k {
        Number => Some(NUM),
        Boolean => Some(BOOL),
        Choice | Image => None,
    }
}
impl Op {
    #[cfg(any(test, feature = "internal-testing"))]
    pub(super) fn run(&self, nodes: &[Op], f: &InputFrame) -> Option<f64> {
        let mut locals = Vec::new();
        self.run_in(nodes, f, &mut locals)
    }
    #[cfg(any(test, feature = "internal-testing"))]
    fn run_in(&self, nodes: &[Op], f: &InputFrame, locals: &mut Vec<(usize, f64)>) -> Option<f64> {
        Some(match self {
            Self::Bind { value, local, body } => {
                let v = nodes[*value].run_in(nodes, f, locals)?;
                locals.push((&nodes[*local] as *const Op as usize, v));
                let out = nodes[*body].run_in(nodes, f, locals);
                locals.pop();
                out?
            }
            Self::Local => {
                let ptr = self as *const Op as usize;
                locals.iter().rev().find_map(|&(id, v)| (id == ptr).then_some(v))?
            }
            Self::Const(n) => *n,
            Self::Load(i, j) => f[*i][*j],
            Self::Truthy { slot, empty } => flag(truthy(f[*slot], *empty)),
            Self::Lookup(value, table) => table.get(nodes[*value].run_in(nodes, f, locals)?),
            Self::Unary(op, x) => op.apply(nodes[*x].run_in(nodes, f, locals)?),
            Self::Lerp { from, factor, to } => {
                let a = nodes[*from].run_in(nodes, f, locals)?;
                a + nodes[*factor].run_in(nodes, f, locals)? * (nodes[*to].run_in(nodes, f, locals)? - a)
            }
            Self::If(c, a, b) => {
                if nodes[*c].run_in(nodes, f, locals)? != 0. {
                    nodes[*a].run_in(nodes, f, locals)?
                } else {
                    nodes[*b].run_in(nodes, f, locals)?
                }
            }
            Self::Guard(c, v) => {
                if nodes[*c].run_in(nodes, f, locals)? == 0. {
                    return None;
                }
                nodes[*v].run_in(nodes, f, locals)?
            }
            Self::Binary(op, l, r) => {
                let (a, b) = (nodes[*l].run_in(nodes, f, locals)?, nodes[*r].run_in(nodes, f, locals)?);
                op.apply(a, b)
            }
        })
    }
    pub(super) fn budget(&self, nodes: &[Op], left: &mut usize) -> Option<()> {
        *left = left.checked_sub(1)?;
        match self {
            Self::If(c, a, b) | Self::Lerp { from: c, factor: a, to: b } => {
                nodes[*c].budget(nodes, left)?;
                nodes[*a].budget(nodes, left)?;
                nodes[*b].budget(nodes, left)?
            }
            Self::Binary(_, a, b) | Self::Guard(a, b) | Self::Bind { value: a, body: b, .. } => {
                nodes[*a].budget(nodes, left)?;
                nodes[*b].budget(nodes, left)?
            }
            Self::Unary(_, x) | Self::Lookup(x, _) => nodes[*x].budget(nodes, left)?,
            _ => (),
        }
        Some(())
    }
}

#[cfg(feature = "archive")]
variants!(ResultKind {
    0 => Number,
    1 => Boolean,
    2 => Choice,
    3 => Image,
});

#[cfg(feature = "archive")]
variants!(Bin {
    0 => Add,
    1 => Sub,
    2 => Mul,
    3 => Div,
    4 => Rem,
    5 => Pow,
    6 => Min,
    7 => Max,
    8 => Compare(a),
});

#[cfg(feature = "archive")]
variants!(LookupKeys {
    0 => Numbers(a),
    1 => StringIds,
});

#[cfg(feature = "archive")]
record!(MatchLookup { keys, outputs, fallback });

#[cfg(feature = "archive")]
impl crate::archive::Wire for alloc::sync::Arc<MatchLookup> {
    fn put(&self, w: &mut crate::archive::Writer) -> crate::archive::Result<()> {
        w.put(self.as_ref())
    }
    fn get(r: &mut crate::archive::Reader<'_>) -> crate::archive::Result<Self> {
        Ok(Self::new(r.get()?))
    }
}
