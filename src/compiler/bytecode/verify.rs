//! Check programs at emission and restoration, never in the evaluation loop.
use super::{Bytecode, Insn, Pc, TEMPS, unpack_cmp, unpack_equal};
use crate::compiler::{CAP, InputField, InputLayout, fused::MAX_FILTERS};
use alloc::vec::Vec;

#[derive(Debug, PartialEq, Eq)]
pub(in crate::compiler) enum Invalid {
    Layout,
    Entry,
    Lookup,
    Range,
    Instruction(usize),
    Uninitialized(u16),
}

impl Bytecode {
    pub(in crate::compiler) fn verify<const MASK: bool>(
        &self,
        layout: &InputLayout,
        mask_len: usize,
    ) -> Result<(), Invalid> {
        if layout.fields.len() + layout.context_inputs.len() > CAP {
            return Err(Invalid::Layout);
        }
        // Dictionary-backed evaluation fills these slots from cached metadata.
        let (mut zoom, mut geometry, mut properties, mut ordered) = (None, None, false, false);
        for (i, field) in layout.fields.iter().enumerate() {
            match field {
                InputField::Zoom if zoom.is_none() => zoom = Some(i as u8),
                InputField::Geometry if geometry.is_none() => geometry = Some(i as u8),
                InputField::Property(_) => properties = true,
                InputField::PropertyOrder(_) => (properties, ordered) = (true, true),
                _ => return Err(Invalid::Layout),
            }
        }
        if (zoom, geometry, properties) != (layout.zoom_slot, layout.geometry_slot, layout.properties) {
            return Err(Invalid::Layout);
        }
        // Ranks are positions in a strictly increasing list of ordering literals.
        let sorted = layout
            .order_strings
            .windows(2)
            .all(|w| crate::expr::js_string_cmp(&w[0], &w[1]) == core::cmp::Ordering::Less);
        if !sorted || ordered == layout.order_strings.is_empty() {
            return Err(Invalid::Layout);
        }
        self.verify_tape::<MASK>(mask_len, |slot| {
            slot < layout.fields.len() || (CAP - layout.context_inputs.len()..CAP).contains(&slot)
        })
    }

    pub(super) fn verify_tape<const MASK: bool>(
        &self,
        mask_len: usize,
        field: impl Fn(usize) -> bool,
    ) -> Result<(), Invalid> {
        if MASK != (mask_len > 0) || mask_len > MAX_FILTERS {
            return Err(Invalid::Layout);
        }
        let tape = self.tape.as_slice();
        let const_len = self.tape.consts().len();
        let set_len = self.tape.sets().len();
        let masks = self.tape.masks();
        if self.start as usize >= tape.len()
            || tape.len() > Pc::MAX as usize + 1
            || !matches!(tape, [Insn::Return | Insn::ReturnMask, Insn::Bail, ..])
        {
            return Err(Invalid::Entry);
        }
        if self.lookups.iter().any(|table| !table.is_valid()) {
            return Err(Invalid::Lookup);
        }
        let bits = |mask: u32| mask >> mask_len == 0;
        for table in &self.ranges {
            if !MASK
                || !field(table.slot)
                || table.masks.len() != table.starts.len() + 1
                || table.starts.first() != Some(&f64::NEG_INFINITY)
                || !table.starts.windows(2).all(|pair| pair[0] < pair[1])
                || !table.masks.iter().copied().all(bits)
            {
                return Err(Invalid::Range);
            }
        }

        // Emission runs backwards. Only earlier entries have been checked, so
        // looking up each successor here also rules out cycles and forward jumps.
        // Each bit denotes a temporary needed on at least one path to a return
        // before that path writes it. A save satisfies that requirement.
        const { assert!(TEMPS <= u16::BITS as usize) };
        let mut required = Vec::<u16>::with_capacity(tape.len());
        for (pc, &op) in tape.iter().enumerate() {
            use Insn::*;
            let invalid = Invalid::Instruction(pc);
            let next = |n: Pc| required.get(n as usize).copied().ok_or(Invalid::Instruction(pc));
            let temp = |i: u8| ((i as usize) < TEMPS).then(|| 1u16 << i).ok_or(Invalid::Instruction(pc));
            let need = match op {
                Return if !MASK && pc == 0 => 0,
                ReturnMask if MASK && pc == 0 => 0,
                Bail if pc == 1 => 0,
                Accept(b, n) if MASK && bits(b) => next(n)?,
                Ranges(i, n) if MASK && (i as usize) < self.ranges.len() => next(n)?,
                Lookup(i, n) if (i as usize) < self.lookups.len() => next(n)?,
                Unary(_, n) => next(n)?,
                Const(k, n) | ConstLeft(_, k, n) | ConstRight(_, k, n) if (k as usize) < const_len => next(n)?,
                Branch(a, b) => next(a)? | next(b)?,
                Load(i, n) if field(i as usize / 2) => next(n)?,
                CheckedLoad(i, _, n) if field(i as usize) => next(n)?,
                NotNan(i, a, b) if field(i as usize / 2) => next(a)? | next(b)?,
                Test(packed, k, a, b)
                    if (k as usize) < const_len && unpack_cmp(packed).is_some_and(|(i, _)| field(i as usize / 2)) =>
                {
                    next(a)? | next(b)?
                }
                Equal(packed, k, a, b) if (k as usize) < const_len && field(unpack_equal(packed).0 as usize / 2) => {
                    next(a)? | next(b)?
                }
                Truthy(i, k, a, b) if (k as usize) < const_len && field(i as usize) => next(a)? | next(b)?,
                NumberTest(packed, k, a, b)
                    if (k as usize) < const_len && unpack_cmp(packed).is_some_and(|(i, _)| field(i as usize)) =>
                {
                    next(a)? | next(b)?
                }
                InSet(i, s, a, b) if (s as usize) < set_len && field(i as usize) => next(a)? | next(b)?,
                TestAccept(packed, k, m, n)
                    if MASK
                        && (k as usize) < const_len
                        && masks.get(m as usize).copied().is_some_and(bits)
                        && unpack_cmp(packed).is_some_and(|(i, _)| field(i as usize / 2)) =>
                {
                    next(n)?
                }
                NumberAccept(packed, k, m, n) | NumCmpAccept(packed, k, m, n)
                    if MASK
                        && (k as usize) < const_len
                        && masks.get(m as usize).copied().is_some_and(bits)
                        && unpack_cmp(packed).is_some_and(|(i, _)| field(i as usize)) =>
                {
                    next(n)?
                }
                EqualAccept(packed, k, m, n)
                    if MASK
                        && (k as usize) < const_len
                        && masks.get(m as usize).copied().is_some_and(bits)
                        && field(unpack_equal(packed).0 as usize / 2) =>
                {
                    next(n)?
                }
                InSetAccept(packed, s, m, n)
                    if MASK
                        && (s as usize) < set_len
                        && masks.get(m as usize).copied().is_some_and(bits)
                        && field((packed & 0x7f) as usize) =>
                {
                    next(n)?
                }
                Save(i, n) | SaveOrdered(i, n) => next(n)? & !temp(i)?,
                Recall(i, n) | Math(_, i, n) => next(n)? | temp(i)?,
                SavedTest(packed, k, a, b) if (k as usize) < const_len => {
                    let (i, _) = unpack_cmp(packed).ok_or(invalid)?;
                    next(a)? | next(b)? | temp(i)?
                }
                Lerp(i, n) if (i as usize) + 1 < TEMPS => next(n)? | temp(i)? | temp(i + 1)?,
                // Keep this exhaustive so new instructions must define their invariants.
                Return | ReturnMask | Bail | Accept(..) | Ranges(..) | Lookup(..) | Const(..) | ConstLeft(..)
                | ConstRight(..) | Load(..) | CheckedLoad(..) | NotNan(..) | Test(..) | Equal(..) | Truthy(..)
                | NumberTest(..) | InSet(..) | TestAccept(..) | NumberAccept(..) | NumCmpAccept(..)
                | EqualAccept(..) | InSetAccept(..) | SavedTest(..) | Lerp(..) => {
                    return Err(invalid);
                }
            };
            required.push(need);
        }
        match required[self.start as usize] {
            0 => Ok(()),
            missing => Err(Invalid::Uninitialized(missing)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ranges as RangeTable, Tape};
    use super::{
        Bytecode, CAP, InputField, InputLayout,
        Insn::{self, *},
        Invalid, MAX_FILTERS, Pc, TEMPS,
    };
    use crate::compiler::ContextInput;

    fn code(ops: &[Insn]) -> Bytecode {
        Bytecode { tape: Tape::from_ops(ops), start: (ops.len() - 1) as Pc, ranges: vec![], lookups: vec![] }
    }

    #[test]
    #[should_panic(expected = "invalid emitted bytecode: Instruction")]
    fn emission_checks_the_actual_input_layout() {
        use crate::compiler::{Arena, Function};
        let arena = Arena::default();
        let root = arena.data(0);
        // Deliberately omit the field referenced by the IR.
        let _ = Function::<false>::build(arena, root, &InputLayout::default(), 0);
    }

    #[cfg(feature = "archive")]
    #[test]
    fn restore_rejects_uninitialized_reads_with_a_valid_checksum() {
        use crate::archive::{Archive, ArchiveBuilder, ArchiveError};
        use crate::compiler::Code;
        use alloc::sync::Arc;
        use serde_json::json;

        let mut expr =
            crate::compile_expression(&json!(["+", ["number", ["get", "x"]], 1]), &json!({"type": "number"}), None)
                .unwrap();
        let program = Arc::get_mut(expr.compiled.as_mut().unwrap()).unwrap();
        // Replace the tape before serialization so all references and the checksum are valid.
        program.function.code = Code::Bytecode(code(&[Return, Bail, Recall(0, 0)]));
        let mut builder = ArchiveBuilder::default();
        builder.expression(&Arc::new(expr)).unwrap();
        let bytes = builder.finish().to_bytes().unwrap();
        let archive = Archive::from_bytes(&bytes).unwrap();
        assert!(matches!(archive.restore(), Err(ArchiveError::Corrupt)));
    }

    #[test]
    fn rejects_invalid_entry_targets_and_operands() {
        let layout = InputLayout::default();
        let mut program = code(&[Return, Bail]);
        program.start = 2;
        assert_eq!(program.verify::<false>(&layout, 0), Err(Invalid::Entry));
        for op in [Branch(0, 2), Branch(3, 1), Lookup(0, 0), Save(TEMPS as u8, 0), Lerp(TEMPS as u8 - 1, 0)] {
            let mut program = code(&[Return, Bail, op, Const(0, 2)]);
            program.tape = Tape(alloc::sync::Arc::new(super::super::TapeData {
                ops: [Return, Bail, op, Const(0, 2)].into(),
                consts: [1.].into(),
                sets: [].into(),
                masks: [].into(),
            }));
            assert_eq!(program.verify::<false>(&layout, 0), Err(Invalid::Instruction(2)), "{op:?}");
        }
    }

    #[test]
    fn every_path_must_save_before_reading() {
        let check = |ops: &[Insn]| code(ops).verify::<false>(&InputLayout::default(), 0);
        assert_eq!(check(&[Return, Bail, Recall(0, 0), Save(0, 2), Branch(3, 2)]), Err(Invalid::Uninitialized(1)));
        assert_eq!(check(&[Return, Bail, Recall(0, 0), Save(0, 2), SaveOrdered(0, 2), Branch(3, 4)]), Ok(()));
        assert_eq!(check(&[Return, Bail, Lerp(0, 0), Save(0, 2)]), Err(Invalid::Uninitialized(2)));
    }

    #[test]
    fn requires_complete_field_metadata() {
        let check = |layout: &InputLayout| code(&[Return, Bail]).verify::<false>(layout, 0);
        let mut layout = InputLayout::default();
        layout.field(InputField::Property("class".into())).unwrap();
        let zoom = layout.field(InputField::Zoom).unwrap() as u8;
        layout.field(InputField::Geometry).unwrap();
        assert_eq!(check(&layout), Ok(()));
        layout.properties = false;
        assert_eq!(check(&layout), Err(Invalid::Layout));
        layout.properties = true;
        layout.zoom_slot = None;
        assert_eq!(check(&layout), Err(Invalid::Layout));
        layout.zoom_slot = Some(zoom);
        layout.geometry_slot = None;
        assert_eq!(check(&layout), Err(Invalid::Layout));
    }

    #[test]
    fn requires_sorted_order_strings_matching_order_fields() {
        let check = |layout: &InputLayout| code(&[Return, Bail]).verify::<false>(layout, 0);
        let mut layout = InputLayout::default();
        // Order literals without a `PropertyOrder` field are rejected.
        layout.order_strings = vec!["a".into()];
        assert_eq!(check(&layout), Err(Invalid::Layout));
        // A `PropertyOrder` field without any literals is rejected.
        layout.order_strings.clear();
        layout.field(InputField::PropertyOrder("code".into())).unwrap();
        assert_eq!(check(&layout), Err(Invalid::Layout));
        // Strictly increasing UTF-16 order is accepted (`\u{1F600}` < `\u{E000}`).
        layout.order_strings = vec!["a".into(), "\u{1F600}".into(), "\u{E000}".into()];
        assert_eq!(check(&layout), Ok(()));
        // Duplicates and out-of-order UTF-16 sequences are rejected.
        layout.order_strings = vec!["a".into(), "a".into()];
        assert_eq!(check(&layout), Err(Invalid::Layout));
        layout.order_strings = vec!["\u{E000}".into(), "\u{1F600}".into()];
        assert_eq!(check(&layout), Err(Invalid::Layout));
    }

    #[test]
    fn numeric_lookups_require_sorted_unique_parser_labels() {
        use crate::compiler::{LookupKeys, MatchLookup};
        let check = |labels: &[(f64, u32)]| {
            let mut program = code(&[Return, Bail, Lookup(0, 0)]);
            program.lookups.push(
                MatchLookup { keys: LookupKeys::Numbers(labels.into()), outputs: vec![10., 20.].into(), fallback: -1. }
                    .into(),
            );
            program.verify::<false>(&InputLayout::default(), 0)
        };
        assert_eq!(check(&[(-1., 1), (0., 0), (2., 1)]), Ok(()));
        assert_eq!(check(&[(2., 0), (1., 1)]), Err(Invalid::Lookup));
        assert_eq!(check(&[(1., 0), (1., 1)]), Err(Invalid::Lookup));
        for key in [-0., f64::NAN, f64::INFINITY, 0.5, 9007199254740992.] {
            assert_eq!(check(&[(key, 0)]), Err(Invalid::Lookup));
        }
        assert_eq!(check(&[(0., 2)]), Err(Invalid::Lookup));
    }

    #[test]
    fn accepts_tail_inputs_but_rejects_gaps() {
        let mut layout = InputLayout::default();
        layout.field(InputField::Zoom).unwrap();
        layout.context_inputs.push(ContextInput::Id);
        let check = |i| code(&[Return, Bail, Load(i, 0)]).verify::<false>(&layout, 0);
        assert_eq!(check(1), Ok(()));
        assert_eq!(check(2), Err(Invalid::Instruction(2)));
        assert_eq!(check((2 * CAP - 1) as u8), Ok(()));
    }

    #[test]
    fn checks_mask_width_and_range_partitions() {
        let mut layout = InputLayout::default();
        layout.field(InputField::Zoom).unwrap();
        let accept = code(&[ReturnMask, Bail, Accept(2, 0)]);
        assert_eq!(accept.verify::<true>(&layout, 1), Err(Invalid::Instruction(2)));
        assert_eq!(accept.verify::<true>(&layout, MAX_FILTERS), Ok(()));
        assert_eq!(accept.verify::<true>(&layout, MAX_FILTERS + 1), Err(Invalid::Layout));
        let mut program = code(&[ReturnMask, Bail, Ranges(0, 0)]);
        program.ranges.push(RangeTable {
            slot: 0,
            starts: vec![f64::NEG_INFINITY, 0., f64::INFINITY],
            masks: vec![0, 1, 2, 0],
        });
        assert_eq!(program.verify::<true>(&layout, 2), Ok(()));
        assert_eq!(program.verify::<true>(&layout, 1), Err(Invalid::Range));
        assert_eq!(program.verify::<true>(&InputLayout::default(), 2), Err(Invalid::Range));
        for cut in [0., -1., f64::NAN] {
            program.ranges[0].starts[2] = cut;
            assert_eq!(program.verify::<true>(&layout, 2), Err(Invalid::Range));
        }
    }
}
