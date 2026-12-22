//! Lower the expression IR to bytecode with explicit branch destinations.
//! Build from the return instructions back toward the entry, so jumps have resolved addresses.
use alloc::sync::Arc;
use alloc::vec::Vec;

use super::{Bin, CmpOp, InputFrame, MatchLookup, Op, Unary, compare, same};

#[cfg(any(debug_assertions, test, feature = "internal-verify-vm", feature = "archive"))]
mod verify;

type Pc = u16;
const RET: Pc = 0;
const MISS: Pc = 1;
const TEMPS: usize = 16;

#[derive(Clone, Copy, Debug)]
enum Insn {
    Return,
    ReturnMask,
    Accept(u32, Pc),
    Bail,
    Const(f64, Pc),
    Load(u8, Pc),
    // As a value both targets are the same. A predicate branches directly.
    Truthy(u8, f64, Pc, Pc),
    CheckedLoad(u8, u8, Pc),
    NotNan(u8, Pc, Pc),
    Unary(Unary, Pc),
    Save(u8, Pc),
    SaveOrdered(u8, Pc),
    Recall(u8, Pc),
    SavedTest(u8, CmpOp, f64, Pc, Pc),
    Math(Bin, u8, Pc),
    ConstLeft(Bin, f64, Pc),
    ConstRight(Bin, f64, Pc),
    Lerp(u8, Pc),
    Branch(Pc, Pc),
    // These instructions test a frame slot against an immediate value.
    Test(u8, CmpOp, f64, Pc, Pc),
    NumberTest(u8, CmpOp, f64, Pc, Pc),
    Ranges(u16, Pc),
    Lookup(u16, Pc),
    Equal(u8, u8, f64, Pc, Pc),
    InSet(u8, u64, Pc, Pc),
}

#[cfg(feature = "internal-filter-profile")]
impl Insn {
    fn name(self) -> &'static str {
        match self {
            Self::Return => "Return",
            Self::ReturnMask => "ReturnMask",
            Self::Accept(..) => "Accept",
            Self::Bail => "Bail",
            Self::Const(..) => "Const",
            Self::Load(..) => "Load",
            Self::Truthy(..) => "Truthy",
            Self::CheckedLoad(..) => "CheckedLoad",
            Self::NotNan(..) => "NotNan",
            Self::Unary(..) => "Unary",
            Self::Save(..) => "Save",
            Self::SaveOrdered(..) => "SaveOrdered",
            Self::Recall(..) => "Recall",
            Self::SavedTest(..) => "SavedTest",
            Self::Math(..) => "Math",
            Self::ConstLeft(..) => "ConstLeft",
            Self::ConstRight(..) => "ConstRight",
            Self::Lerp(..) => "Lerp",
            Self::Branch(..) => "Branch",
            Self::Test(..) => "Test",
            Self::NumberTest(..) => "NumberTest",
            Self::Ranges(..) => "Ranges",
            Self::Lookup(..) => "Lookup",
            Self::Equal(..) => "Equal",
            Self::InSet(..) => "InSet",
        }
    }
}

#[derive(Debug)]
pub(super) struct Bytecode {
    tape: Tape,
    start: Pc,
    ranges: Vec<Ranges>,
    lookups: Vec<Arc<MatchLookup>>,
}

fn load_test(nodes: &[Op], op: &Op) -> Option<(u8, CmpOp, f64)> {
    if let Op::Binary(Bin::Compare(c), a, b) = op
        && let (Op::Load(i, j), Op::Const(k)) = (&nodes[*a], &nodes[*b])
    {
        return Some(((2 * i + j) as u8, *c, *k));
    }
    None
}

fn number_test(nodes: &[Op], expr: &Op) -> Option<(usize, CmpOp, f64)> {
    if let Op::Binary(Bin::Compare(c), a, b) = expr
        && let (Op::Guard(check, value), Op::Const(n)) = (&nodes[*a], &nodes[*b])
        && let Some((tag, CmpOp::Eq, super::NUM)) = load_test(nodes, &nodes[*check])
        && let Op::Load(slot, 1) = nodes[*value]
        && tag as usize == 2 * slot
    {
        return Some((slot, *c, *n));
    }
    None
}

#[derive(Debug)]
struct Ranges {
    slot: usize,
    starts: Vec<f64>,
    masks: Vec<u32>,
}

impl Ranges {
    // Split one numeric input into intervals with constant filter results. Store the mask at each interval's start.
    fn build(nodes: &[Op], expr: &Op) -> Option<Self> {
        // Limit table construction work. Convert an exclusive bound into the next representable inclusive bound.
        fn insert(cuts: &mut Vec<f64>, x: f64) -> Option<()> {
            let at = cuts.partition_point(|&v| v < x);
            if cuts.get(at) != Some(&x) {
                if cuts.len() == 64 {
                    return None;
                }
                cuts.insert(at, x);
            }
            Some(())
        }
        fn visit(nodes: &[Op], op: &Op, slot: &mut Option<usize>, cuts: &mut Vec<f64>) -> Option<()> {
            match op {
                Op::Const(_) => Some(()),
                Op::Binary(Bin::Add, x, y) => {
                    visit(nodes, &nodes[*x], slot, cuts)?;
                    visit(nodes, &nodes[*y], slot, cuts)
                }
                Op::If(c, x, y) => {
                    visit(nodes, &nodes[*c], slot, cuts)?;
                    visit(nodes, &nodes[*x], slot, cuts)?;
                    visit(nodes, &nodes[*y], slot, cuts)
                }
                _ => {
                    let (field, cmp, n) = number_test(nodes, op)?;
                    if *slot.get_or_insert(field) != field || !n.is_finite() {
                        return None;
                    }
                    match cmp {
                        CmpOp::Lt | CmpOp::Ge => insert(cuts, n)?,
                        CmpOp::Le | CmpOp::Gt => insert(cuts, n.next_up())?,
                        CmpOp::Eq | CmpOp::Ne => {
                            insert(cuts, n)?;
                            insert(cuts, n.next_up())?;
                        }
                    }
                    Some(())
                }
            }
        }
        let mut starts = Vec::new();
        let mut field = None;
        visit(nodes, expr, &mut field, &mut starts)?;
        let slot = field?;
        if starts.len() < 3 {
            return None;
        }
        // Scalar emission bypasses mask optimization, so building the probe cannot recurse into Ranges.
        let probe = Bytecode::build(nodes, expr, false)?;
        // The probe runs before the enclosing filter is verified. Only this slot is populated.
        #[cfg(any(debug_assertions, test, feature = "internal-verify-vm"))]
        probe.verify_tape::<false>(0, |i| i == slot && i < super::CAP).expect("invalid range probe");
        let mut frame = [[0.; 2]; super::CAP];
        // Keep the table only if a missing numeric input triggers fallback.
        if probe.run(&frame).is_some() {
            return None;
        }
        starts.insert(0, f64::NEG_INFINITY);
        // Reserve an extra mask for an unordered input.
        let masks = core::iter::once(f64::NAN)
            .chain(starts.iter().copied())
            .map(|x| {
                frame[slot] = [super::NUM, x];
                Some(probe.run(&frame)? as u32)
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self { slot, starts, masks })
    }
}

// Encode an interned string test as a bit set with separate outcomes for unknown strings and other types.
fn string_set(nodes: &[Op], expr: &Op) -> Option<(u8, u64, bool)> {
    let Op::If(tag, chain, default) = expr else { return None };
    let (i, CmpOp::Eq, super::STR) = load_test(nodes, &nodes[*tag])? else { return None };
    let Op::Const(miss) = nodes[*default] else { return None };
    if i % 2 != 0 {
        return None;
    }
    let mut expr = &nodes[*chain];
    let mut set = 0;
    while let Op::If(c, yes, no) = expr {
        let (j, CmpOp::Eq, key) = load_test(nodes, &nodes[*c])? else { return None };
        let Op::Const(hit) = nodes[*yes] else { return None };
        if j != i + 1 || key != (key as u8) as f64 || key >= 64. {
            return None;
        }
        if (hit != 0.) == (miss != 0.) {
            return None;
        }
        set |= 1u64 << key as u8;
        expr = &nodes[*no];
    }
    if !matches!(expr, Op::Const(n) if (*n != 0.) == (miss != 0.)) || set == 0 {
        return None;
    }
    Some((i / 2, set, miss != 0.))
}

// Instructions are emitted backwards. Only slots below the current depth
// are live: their saves dominate every path to this instruction. Sibling
// branches cannot see each other's temporaries.
struct Emitter<'a> {
    nodes: &'a [Op],
    tape: Vec<Insn>,
    ranges: Vec<Ranges>,
    lookups: Vec<Arc<MatchLookup>>,
    saved: [Option<&'a Op>; TEMPS],
}

impl Bytecode {
    #[cfg(any(test, feature = "internal-testing"))]
    pub(super) fn instruction_count(&self) -> usize {
        // Exclude the two fixed return and bailout entries.
        self.tape.as_slice().len() - 2
    }

    pub(super) fn build(nodes: &[Op], root: &Op, mask: bool) -> Option<Self> {
        let mut p = Emitter {
            nodes,
            tape: vec![Insn::Return, Insn::Bail],
            ranges: Vec::new(),
            lookups: Vec::new(),
            saved: [None; TEMPS],
        };
        let start = if mask {
            p.tape[0] = Insn::ReturnMask;
            p.mask(root, RET)?
        } else {
            p.value(root, 0, RET)?
        };
        Some(Self { tape: Tape(p.tape.into()), start, ranges: p.ranges, lookups: p.lookups })
    }
}

impl<'a> Emitter<'a> {
    fn lookup(&self, expr: &Op, d: u8) -> Option<u8> {
        if matches!(expr, Op::Const(_) | Op::Load(..)) {
            return None;
        }
        self.saved[..d as usize]
            .iter()
            .position(|v| v.is_some_and(|x| core::ptr::eq(x, expr) || same(self.nodes, x, expr)))
            .map(|i| i as u8)
    }

    fn emit(&mut self, i: Insn) -> Option<Pc> {
        let pc = self.tape.len().try_into().ok()?;
        self.tape.push(i);
        Some(pc)
    }
    // This lowering applies to sums of disjoint filter masks. Scalar arithmetic uses the value emitter.
    fn mask(&mut self, expr: &'a Op, next: Pc) -> Option<Pc> {
        match expr {
            Op::Const(0.) => Some(next),
            Op::Const(n) => self.emit(Insn::Accept(*n as u32, next)),
            Op::Binary(Bin::Add, a, b) => {
                if let Some(ranges) = Ranges::build(self.nodes, expr) {
                    let table = self.ranges.len().try_into().ok()?;
                    self.ranges.push(ranges);
                    return self.emit(Insn::Ranges(table, next));
                }
                let rhs = self.mask(&self.nodes[*b], next)?;
                self.mask(&self.nodes[*a], rhs)
            }
            Op::If(c, a, b) => {
                let y = self.mask(&self.nodes[*a], next)?;
                let n = self.mask(&self.nodes[*b], next)?;
                self.branch(&self.nodes[*c], 0, y, n)
            }
            _ => None,
        }
    }
    fn branch(&mut self, expr: &'a Op, d: u8, yes: Pc, no: Pc) -> Option<Pc> {
        if let Op::Truthy { slot, empty } = expr {
            return self.emit(Insn::Truthy(*slot as u8, *empty, yes, no));
        }
        if let Some((i, c, v)) = load_test(self.nodes, expr) {
            return self.emit(Insn::Test(i, c, v, yes, no));
        }
        // Step and interpolate guard their input with x == x. A direct
        // load is pure and the guard must still reject NaN.
        if let Op::Binary(Bin::Compare(CmpOp::Eq), a, b) = expr
            && a == b
            && let Op::Load(i, j) = self.nodes[*a]
        {
            return self.emit(Insn::NotNan((2 * i + j) as u8, yes, no));
        }
        if let Op::Binary(Bin::Compare(c), a, b) = expr
            && let Op::Const(n) = self.nodes[*b]
            && let Some(slot) = self.lookup(&self.nodes[*a], d)
        {
            return self.emit(Insn::SavedTest(slot, *c, n, yes, no));
        }
        // Check the numeric input type at the point where the predicate is executed.
        if let Some((slot, c, n)) = number_test(self.nodes, expr) {
            return self.emit(Insn::NumberTest(slot as u8, c, n, yes, no));
        }
        match expr {
            Op::Const(n) => Some(if *n != 0. { yes } else { no }),
            Op::Guard(cond, val) => {
                let pass = self.branch(&self.nodes[*val], d, yes, no)?;
                self.branch(&self.nodes[*cond], d, pass, MISS)
            }
            Op::If(cond, a, b) => {
                if let Some((slot, set, invert)) = string_set(self.nodes, expr) {
                    let (y, n) = if invert { (no, yes) } else { (yes, no) };
                    return self.emit(Insn::InSet(slot, set, y, n));
                }
                // Combine a tag check and an equality test with a shared false destination.
                if let Some((i, CmpOp::Eq, t)) = load_test(self.nodes, &self.nodes[*cond])
                    && let Some((j, CmpOp::Eq, v)) = load_test(self.nodes, &self.nodes[*a])
                    && i % 2 == 0
                    && j == i + 1
                    && t == t as u8 as f64
                    && matches!(self.nodes[*b], Op::Const(0.0))
                {
                    return self.emit(Insn::Equal(i, t as u8, v, yes, no));
                }
                let y = self.branch(&self.nodes[*a], d, yes, no)?;
                let n = self.branch(&self.nodes[*b], d, yes, no)?;
                self.branch(&self.nodes[*cond], d, y, n)
            }
            Op::Binary(Bin::Compare(CmpOp::Eq), a, b) if matches!(self.nodes[*b], Op::Const(0.0)) => {
                self.branch(&self.nodes[*a], d, no, yes)
            }
            _ => {
                let check = self.emit(Insn::Branch(yes, no))?;
                self.value(expr, d, check)
            }
        }
    }
    fn value(&mut self, expr: &'a Op, d: u8, next: Pc) -> Option<Pc> {
        if let Some(slot) = self.lookup(expr, d) {
            return self.emit(Insn::Recall(slot, next));
        }
        match expr {
            Op::Bind { value, local, body } => {
                *self.saved.get_mut(d as usize)? = Some(&self.nodes[*local]);
                let body = self.value(&self.nodes[*body], d + 1, next)?;
                let save = self.emit(Insn::Save(d, body))?;
                self.value(&self.nodes[*value], d, save)
            }
            Op::Local => None, // A bound local was already handled by lookup.
            Op::Const(n) => self.emit(Insn::Const(*n, next)),
            Op::Load(i, j) => self.emit(Insn::Load((2 * i + j) as u8, next)),
            Op::Truthy { slot, empty } => self.emit(Insn::Truthy(*slot as u8, *empty, next, next)),
            Op::Lookup(value, table) => {
                let index = self.lookups.len().try_into().ok()?;
                self.lookups.push(table.clone());
                let pc = self.emit(Insn::Lookup(index, next))?;
                self.value(&self.nodes[*value], d, pc)
            }
            Op::Unary(op, x) => {
                let pc = self.emit(Insn::Unary(*op, next))?;
                self.value(&self.nodes[*x], d, pc)
            }
            Op::Lerp { from, factor, to } => {
                // Evaluate the lower endpoint once, inside the selected interval.
                if d as usize + 1 >= TEMPS {
                    #[cfg(feature = "internal-filter-profile")]
                    super::diagnostics::reject(super::diagnostics::Fallback::TemporaryLimit);
                    return None;
                }
                self.saved[d as usize] = Some(&self.nodes[*from]);
                self.saved[d as usize + 1] = Some(&self.nodes[*factor]);
                let apply = self.emit(Insn::Lerp(d, next))?;
                let end = self.value(&self.nodes[*to], d + 2, apply)?;
                let save_factor = self.emit(Insn::Save(d + 1, end))?;
                let scale = self.value(&self.nodes[*factor], d + 1, save_factor)?;
                let save_from = self.emit(Insn::Save(d, scale))?;
                self.value(&self.nodes[*from], d, save_from)
            }
            Op::Binary(op, a, b) => {
                // Constants need neither a scratch slot nor a separate load. Keep
                // operand order even for the implicit initial 0 + x and 1 * x.
                if let Op::Const(n) = self.nodes[*a] {
                    let apply = self.emit(Insn::ConstLeft(*op, n, next))?;
                    return self.value(&self.nodes[*b], d, apply);
                }
                if let Op::Const(n) = self.nodes[*b] {
                    let apply = self.emit(Insn::ConstRight(*op, n, next))?;
                    return self.value(&self.nodes[*a], d, apply);
                }
                if d as usize >= TEMPS {
                    #[cfg(feature = "internal-filter-profile")]
                    super::diagnostics::reject(super::diagnostics::Fallback::TemporaryLimit);
                    return None;
                }
                self.saved[d as usize] = Some(&self.nodes[*a]);
                let apply = self.emit(Insn::Math(*op, d, next))?;
                let rhs = self.value(&self.nodes[*b], d + 1, apply)?;
                let save = self.emit(Insn::Save(d, rhs))?;
                self.value(&self.nodes[*a], d, save)
            }
            Op::If(c, a, b) => {
                let y = self.value(&self.nodes[*a], d, next)?;
                let n = self.value(&self.nodes[*b], d, next)?;
                self.branch(&self.nodes[*c], d, y, n)
            }
            Op::Guard(c, v) => {
                // Step and interpolate already evaluate their input in the
                // NaN guard. Keep it for all stop tests and the selected arm.
                if let Op::Binary(Bin::Compare(CmpOp::Eq), a, b) = &self.nodes[*c]
                    && a == b
                    && !matches!(self.nodes[*a], Op::Load(..) | Op::Const(_))
                    && (d as usize) < TEMPS
                {
                    self.saved[d as usize] = Some(&self.nodes[*a]);
                    let pass = self.value(&self.nodes[*v], d + 1, next)?;
                    let save = self.emit(Insn::SaveOrdered(d, pass))?;
                    return self.value(&self.nodes[*a], d, save);
                }
                if let Op::Load(slot, 1) = self.nodes[*v]
                    && let Some((tag, CmpOp::Eq, kind)) = load_test(self.nodes, &self.nodes[*c])
                    && tag as usize == 2 * slot
                    && kind == kind as u8 as f64
                {
                    return self.emit(Insn::CheckedLoad(slot as u8, kind as u8, next));
                }
                let pass = self.value(&self.nodes[*v], d, next)?;
                self.branch(&self.nodes[*c], d, pass, MISS)
            }
        }
    }
}

impl Bytecode {
    pub(super) fn run(&self, frame: &InputFrame) -> Option<f64> {
        let data = frame.as_flattened();
        let mut scratch = [0.; TEMPS];
        #[cfg(feature = "internal-filter-profile")]
        crate::filter_profile::update(|p| p.vm_calls += 1);
        let mut pc = self.start;
        let mut acc = 0.;
        let mut mask = 0u32;
        loop {
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|p| {
                p.instructions += 1;
                *p.opcodes.entry(self.tape.as_slice()[pc as usize].name()).or_default() += 1;
                if matches!(
                    self.tape.as_slice()[pc as usize],
                    Insn::Truthy(..)
                        | Insn::NotNan(..)
                        | Insn::SavedTest(..)
                        | Insn::Test(..)
                        | Insn::NumberTest(..)
                        | Insn::InSet(..)
                        | Insn::Equal(..)
                        | Insn::Branch(..)
                ) {
                    p.branches += 1;
                }
            });
            pc = match self.tape.as_slice()[pc as usize] {
                Insn::Return => return Some(acc),
                Insn::Bail => return None,
                Insn::ReturnMask => return Some(mask as f64),
                Insn::Accept(bits, next) => {
                    mask |= bits;
                    next
                }
                Insn::Const(n, next) => {
                    acc = n;
                    next
                }
                Insn::Load(i, next) => {
                    acc = data[i as usize];
                    next
                }
                Insn::Truthy(slot, empty, yes, no) => {
                    let result = super::truthy(frame[slot as usize], empty);
                    acc = super::flag(result);
                    if result { yes } else { no }
                }
                Insn::CheckedLoad(slot, kind, next) => {
                    let [tag, value] = frame[slot as usize];
                    if tag != kind as f64 {
                        return None;
                    }
                    acc = value;
                    next
                }
                Insn::NotNan(i, y, n) => {
                    if data[i as usize].is_nan() {
                        n
                    } else {
                        y
                    }
                }
                Insn::Unary(op, next) => {
                    acc = op.apply(acc);
                    next
                }
                Insn::Save(i, next) => {
                    scratch[i as usize] = acc;
                    next
                }
                Insn::SaveOrdered(i, next) => {
                    if acc.is_nan() {
                        return None;
                    }
                    scratch[i as usize] = acc;
                    next
                }
                Insn::Recall(i, next) => {
                    acc = scratch[i as usize];
                    next
                }
                Insn::SavedTest(i, c, v, y, n) => {
                    if compare(c, scratch[i as usize], v) {
                        y
                    } else {
                        n
                    }
                }
                Insn::Math(op, i, next) => {
                    acc = op.apply(scratch[i as usize], acc);
                    next
                }
                Insn::ConstLeft(op, x, next) => {
                    acc = op.apply(x, acc);
                    next
                }
                Insn::ConstRight(op, x, next) => {
                    acc = op.apply(acc, x);
                    next
                }
                Insn::Lerp(i, next) => {
                    let from = scratch[i as usize];
                    acc = from + scratch[i as usize + 1] * (acc - from);
                    next
                }
                Insn::Test(i, c, v, y, n) => {
                    if compare(c, data[i as usize], v) {
                        y
                    } else {
                        n
                    }
                }
                Insn::Lookup(table, next) => {
                    acc = self.lookups[table as usize].get(acc);
                    next
                }
                Insn::Ranges(table, next) => {
                    let r = &self.ranges[table as usize];
                    let [tag, value] = frame[r.slot];
                    if tag != super::NUM {
                        return None;
                    }
                    mask |= r.masks[r.starts.partition_point(|&x| x <= value)];
                    next
                }
                Insn::NumberTest(i, c, v, y, n) => {
                    let [tag, value] = frame[i as usize];
                    if tag != super::NUM {
                        return None;
                    }
                    if compare(c, value, v) { y } else { n }
                }
                Insn::InSet(i, set, y, n) => {
                    let [tag, id] = frame[i as usize];
                    // A string slot carries an integer ID assigned during input encoding.
                    let bit = id as i32;
                    if tag == super::STR && (0..64).contains(&bit) && (set >> bit) & 1 != 0 { y } else { n }
                }
                Insn::Equal(i, t, v, y, n) => {
                    if data[i as usize] == t as f64 && data[i as usize + 1] == v {
                        y
                    } else {
                        n
                    }
                }
                Insn::Branch(y, n) => {
                    if acc != 0. {
                        y
                    } else {
                        n
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler::{Arena, CAP, Function, InputLayout, MODE, NUM, NodeId, STR, flag};

    fn run(arena: &Arena, id: NodeId, frame: &InputFrame) -> Option<f64> {
        let nodes = arena.nodes();
        nodes[id].run(&nodes, frame)
    }
    fn build(arena: &Arena, root: NodeId, mask: bool) -> Option<Bytecode> {
        let nodes = arena.nodes();
        Bytecode::build(&nodes, &nodes[root], mask)
    }
    fn ranges(arena: &Arena, root: NodeId) -> Option<Ranges> {
        let nodes = arena.nodes();
        Ranges::build(&nodes, &nodes[root])
    }
    #[test]
    fn scalar_operators_preserve_guard_and_float_semantics() {
        let arena = Arena::default();
        let input = arena.guard(arena.test(0, NUM), arena.data(0));
        let mut frame = [[0.; 2]; CAP];
        for op in [CmpOp::Eq, CmpOp::Ne, CmpOp::Lt, CmpOp::Gt, CmpOp::Le, CmpOp::Ge] {
            let predicate = arena.cmp(op, input, arena.lit(0.));
            let value = arena.branch(
                predicate,
                arena.bin(Bin::Div, arena.lit(1.), input),
                arena.push(Op::Unary(Unary::Neg, input)),
            );
            let code = build(&arena, value, false).unwrap();
            assert!(matches!(code.tape.as_slice()[code.start as usize], Insn::NumberTest(..)));
            for tag in [NUM, 0.] {
                for x in [-1., -0., 0., 1., f64::INFINITY, f64::NAN] {
                    frame[0] = [tag, x];
                    assert_eq!(code.run(&frame).map(f64::to_bits), run(&arena, value, &frame).map(f64::to_bits));
                }
            }
        }
    }

    #[test]
    fn numeric_mask_preserves_boundaries_and_the_outer_guard() {
        let arena = Arena::default();
        let x = arena.guard(arena.test(0, NUM), arena.data(0));
        let predicates = [
            (CmpOp::Ge, -1.),
            (CmpOp::Le, -0.),
            (CmpOp::Eq, 0.),
            (CmpOp::Ne, 7.),
            (CmpOp::Lt, 20.),
            (CmpOp::Gt, f64::MAX),
        ];
        let mask = predicates.iter().enumerate().fold(arena.lit(0.), |acc, (bit, &(op, n))| {
            let check = arena.cmp(op, x, arena.lit(n));
            arena.bin(Bin::Add, acc, arena.branch(check, arena.lit((1u32 << bit) as f64), arena.lit(0.)))
        });
        // A missing number in a skipped branch cannot cancel the decisions of the other filters.
        let root = arena.bin(Bin::Add, arena.branch(arena.test(1, STR), mask, arena.lit(0.)), arena.lit(64.));
        let code = build(&arena, root, true).unwrap();
        assert_eq!(code.ranges.len(), 1);
        let mut frame = [[0.; 2]; CAP];
        for outer in [0., STR] {
            frame[1][0] = outer;
            for tag in [0., NUM, STR] {
                for (_, n) in predicates {
                    for value in [n.next_down(), n, n.next_up(), f64::NEG_INFINITY, f64::INFINITY, f64::NAN] {
                        frame[0] = [tag, value];
                        assert_eq!(code.run(&frame), run(&arena, root, &frame));
                    }
                }
            }
        }
    }

    #[test]
    #[should_panic(expected = "invalid range probe")]
    fn checks_probe_before_reading_the_frame() {
        let arena = Arena::default();
        let x = arena.guard(arena.test(CAP, NUM), arena.data(CAP));
        let root = (0..3).fold(arena.lit(0.), |mask, i| {
            let test = arena.cmp(CmpOp::Ge, x, arena.lit(i as f64));
            arena.bin(Bin::Add, mask, arena.branch(test, arena.lit(1.), arena.lit(0.)))
        });
        let _ = ranges(&arena, root);
    }

    #[test]
    fn mixed_slots_and_large_tables_keep_individual_tests() {
        let arena = Arena::default();
        let term = |i, n| {
            arena.branch(
                arena.cmp(CmpOp::Ge, arena.guard(arena.test(i, NUM), arena.data(i)), arena.lit(n)),
                arena.lit(1.),
                arena.lit(0.),
            )
        };
        let thresholds = |count| (0..count).fold(arena.lit(0.), |acc, i| arena.bin(Bin::Add, acc, term(0, i as f64)));
        assert!(ranges(&arena, arena.bin(Bin::Add, thresholds(5), term(1, 4.))).is_none());
        assert!(ranges(&arena, thresholds(65)).is_none());
        assert!(ranges(&arena, arena.branch(arena.lit(0.), thresholds(5), arena.lit(0.))).is_none());
    }

    #[test]
    fn string_sets_preserve_unknown_and_non_string_fallbacks() {
        let arena = Arena::default();
        for default in [false, true] {
            for last in [63., 64.] {
                let chain = [0., 3., last].into_iter().fold(arena.lit(flag(default)), |rest, id| {
                    arena.branch(arena.cmp(CmpOp::Eq, arena.data(1), arena.lit(id)), arena.lit(flag(!default)), rest)
                });
                let condition = arena.branch(arena.test(1, STR), chain, arena.lit(flag(default)));
                let root = arena.branch(condition, arena.lit(8.), arena.lit(0.));
                let code = build(&arena, root, true).unwrap();
                assert_eq!(matches!(code.tape.as_slice()[code.start as usize], Insn::InSet(..)), last < 64.);
                let mut frame = [[0.; 2]; CAP];
                for tag in [0., NUM, STR] {
                    for id in [-1., 0., 1., 3., 63., 64., 65.] {
                        frame[1] = [tag, id];
                        assert_eq!(code.run(&frame), run(&arena, root, &frame));
                    }
                }
            }
        }
    }

    #[test]
    fn saved_expressions_are_local_to_a_live_slot() {
        let arena = Arena::default();
        // Independent IR nodes for the same expression. Its type guard must
        // run only on the selected path, once for each new input frame.
        let value = || arena.bin(Bin::Sub, arena.guard(arena.test(0, NUM), arena.data(0)), arena.lit(1.));
        let repeated = arena.bin(Bin::Div, value(), arena.bin(Bin::Add, arena.lit(2.), value()));
        let root = arena.branch(arena.test(1, NUM), repeated, arena.lit(7.));
        let code = build(&arena, root, false).unwrap();
        assert_eq!(code.tape.as_slice().iter().filter(|i| matches!(i, Insn::CheckedLoad(..))).count(), 1);
        assert!(code.tape.as_slice().iter().any(|i| matches!(i, Insn::Recall(..))));
        let mut frame = [[0.; 2]; CAP];
        for (tag, n, active) in [(NUM, 2., NUM), (0., 0., 0.), (NUM, 5., NUM), (STR, 1., NUM)] {
            frame[0] = [tag, n];
            frame[1][0] = active;
            assert_eq!(code.run(&frame), run(&arena, root, &frame));
        }

        // Each sibling starts with no live slots.
        let a = arena.bin(Bin::Sub, value(), value());
        let b = arena.bin(Bin::Div, value(), arena.lit(2.));
        let code = build(&arena, arena.branch(arena.test(1, NUM), a, b), false).unwrap();
        frame[0] = [NUM, 5.];
        for (tag, expected) in [(0., 2.), (NUM, 0.)] {
            frame[1][0] = tag;
            assert_eq!(code.run(&frame), Some(expected));
        }
    }

    #[test]
    fn computed_stop_input_is_checked_once_and_nan_still_bails() {
        let arena = Arena::default();
        let x = arena.bin(Bin::Div, arena.guard(arena.test(0, NUM), arena.data(0)), arena.data(1));
        let result = arena.branch(arena.cmp(CmpOp::Lt, x, arena.lit(1.)), arena.lit(3.), arena.lit(4.));
        let root = arena.guard(arena.cmp(CmpOp::Eq, x, x), result);
        let code = build(&arena, root, false).unwrap();
        assert!(code.tape.as_slice().iter().any(|i| matches!(i, Insn::SavedTest(..))));
        assert_eq!(code.tape.as_slice().iter().filter(|i| matches!(i, Insn::Math(Bin::Div, ..))).count(), 1);
        let mut frame = [[0.; 2]; CAP];
        for (n, denom) in [(0., 0.), (1., 0.), (-1., 0.), (1., 1.), (1.0_f64.next_down(), 1.)] {
            frame[0] = [NUM, n];
            frame[1] = [NUM, denom];
            assert_eq!(code.run(&frame), run(&arena, root, &frame));
        }
    }

    #[test]
    fn immediate_operands_preserve_order_and_float_bits() {
        let arena = Arena::default();
        let mut frame = [[0.; 2]; CAP];
        for op in [Bin::Add, Bin::Sub, Bin::Mul, Bin::Div, Bin::Compare(CmpOp::Le)] {
            for n in [-0., 0., -3.5] {
                for expr in [arena.bin(op, arena.lit(n), arena.data(0)), arena.bin(op, arena.data(0), arena.lit(n))] {
                    let code = build(&arena, expr, false).unwrap();
                    assert!(!code.tape.as_slice().iter().any(|i| matches!(i, Insn::Save(..))));
                    for x in [-1., -0., 0., 1., f64::INFINITY] {
                        frame[0] = [NUM, x];
                        let a = code.run(&frame).unwrap();
                        let b = run(&arena, expr, &frame).unwrap();
                        assert!(a.to_bits() == b.to_bits() || (a.is_nan() && b.is_nan()));
                    }
                }
            }
        }
    }

    #[test]
    fn immediate_operands_do_not_exhaust_temporaries() {
        let arena = Arena::default();
        MODE.set(1);
        let expr = (0..=TEMPS).fold(arena.lit(1.), |e, _| arena.bin(Bin::Add, arena.lit(1.), e));
        let f = Function::<false>::build(arena, expr, &InputLayout::default(), 0).unwrap();
        assert_eq!(f.eval(&[[0.; 2]; CAP]), Some((TEMPS + 2) as f64));
        assert!(matches!(f.code, super::super::Code::Bytecode(_)));
    }

    #[test]
    fn excess_temporaries_reject_the_entire_program() {
        let arena = Arena::default();
        let expr = (0..=TEMPS).fold(arena.data(0), |e, _| arena.bin(Bin::Add, arena.data(0), e));
        let inputs = InputLayout::default();
        assert!(Function::<false>::build(arena, expr, &inputs, 0).is_none());
    }

    #[test]
    fn deep_line_width_falls_back_to_individual_evaluation() {
        use crate::analysis::ExecutionPath;
        use crate::plan::LayerPlan;
        use crate::style::{Paint, Style};
        use serde_json::json;

        let width = (0..=TEMPS).fold(json!(["get", "n"]), |rhs, _| json!(["+", ["get", "n"], rhs]));
        let doc = Style::parse_lenient(json!({"layers": [{
            "id": "road", "type": "line", "paint": {"line-width": width}
        }]}));
        let layer = &doc.layers()[0];
        let property = layer.paint(Paint::LineWidth);
        assert_eq!(property.as_expression().unwrap().explain().execution, ExecutionPath::Interpreted);
        let plan = LayerPlan::new(doc.layers(), [Paint::LineWidth]).unwrap();
        let feature = crate::compiler::checks::feature(json!({"n": 2}));
        let ctx = crate::EvalContext::at_zoom(12.).with_feature(&feature);
        let expected = 2. * (TEMPS + 2) as f64;
        assert_eq!(property.evaluate(&ctx).as_f64(), Some(expected));
        let mut results = Vec::new();
        plan.scan(ctx.environment()).evaluate(&feature, |_, row| results.push(row[0].as_f64())).unwrap();
        assert_eq!(results, [Some(expected)]);
    }
}

// Only the immutable instructions are shared. Jump targets are local to a
// tape and are checked against each program's own input and lookup tables.
#[derive(Debug, Clone)]
pub(crate) struct Tape(Arc<[Insn]>);

impl Tape {
    fn as_slice(&self) -> &[Insn] {
        &self.0
    }
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    variants!(Insn {
        0 => Return,
        // Tag 1 was Store, which was never valid in archived scalar programs.
        2 => ReturnMask,
        3 => Accept(a, b),
        4 => Bail,
        5 => Const(a, b),
        6 => Load(a, b),
        7 => Truthy(a, b, c, d),
        8 => CheckedLoad(a, b, c),
        9 => NotNan(a, b, c),
        10 => Unary(a, b),
        11 => Save(a, b),
        12 => SaveOrdered(a, b),
        13 => Recall(a, b),
        14 => SavedTest(a, b, c, d, e),
        15 => Math(a, b, c),
        16 => ConstLeft(a, b, c),
        17 => ConstRight(a, b, c),
        18 => Lerp(a, b),
        19 => Branch(a, b),
        20 => Test(a, b, c, d, e),
        21 => NumberTest(a, b, c, d, e),
        22 => Ranges(a, b),
        23 => Lookup(a, b),
        24 => Equal(a, b, c, d, e),
        25 => InSet(a, b, c, d),
    });

    use crate::archive::{Reader, Result, Wire, Writer};
    impl Wire for Tape {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.put(&self.0.len())?;
            for op in self.0.iter() {
                w.put(op)?;
            }
            Ok(())
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            Ok(Self(r.get::<Vec<Insn>>()?.into()))
        }
    }
    impl Wire for Bytecode {
        fn put(&self, w: &mut Writer) -> Result<()> {
            w.tape(&self.tape)?;
            w.put(&self.start)?;
            w.put(&self.ranges)?;
            w.put(&self.lookups)
        }
        fn get(r: &mut Reader<'_>) -> Result<Self> {
            Ok(Self { tape: r.tape()?, start: r.get()?, ranges: r.get()?, lookups: r.get()? })
        }
    }

    record!(Ranges { slot, starts, masks });
}
