//! Build and execute scalar and filter-mask bytecode functions.
use super::*;

pub(super) struct Function<const MASK: bool = false> {
    pub(super) code: Code,
    pub(super) results: tile_inputs::StringResultCache,
}

pub(super) enum Code {
    Bytecode(bytecode::Bytecode),
    #[cfg(any(test, feature = "internal-testing"))]
    Tree(Vec<Op>, NodeId),
}

impl<const MASK: bool> Function<MASK> {
    pub(super) fn build(arena: Arena, ir: NodeId, inputs: &InputLayout, _mask_len: usize) -> Option<Self> {
        let ops = arena.into_nodes();
        let nodes = ops.as_slice();
        let mut budget = MAX_OPS;
        let within_budget = nodes[ir].budget(nodes, &mut budget);
        #[cfg(feature = "internal-filter-profile")]
        if within_budget.is_none() {
            diagnostics::reject(diagnostics::Fallback::OperationLimit);
        }
        within_budget?;
        // Only differential tests and benchmarks explicitly request the IR interpreter.
        // A failed VM build follows the same fallback as an exceeded budget.
        #[cfg(any(test, feature = "internal-testing"))]
        if !VM_ENABLED.get() {
            return Some(Self { code: Code::Tree(ops, ir), results: tile_inputs::StringResultCache::new(inputs) });
        }
        let bytecode = bytecode::Bytecode::build(nodes, &nodes[ir], MASK);
        #[cfg(feature = "internal-filter-profile")]
        if bytecode.is_none() {
            diagnostics::reject(diagnostics::Fallback::Emission);
        }
        let bytecode = bytecode?;
        #[cfg(any(debug_assertions, test, feature = "internal-verify-vm"))]
        bytecode.verify::<MASK>(inputs, _mask_len).expect("invalid emitted bytecode");
        let code = Code::Bytecode(bytecode);
        Some(Self { code, results: tile_inputs::StringResultCache::new(inputs) })
    }
    pub(super) fn eval(&self, frame: &InputFrame) -> Option<f64> {
        let cell = self.results.cell(frame);
        #[cfg(feature = "internal-filter-profile")]
        if cell.is_some() {
            crate::filter_profile::update(|p| p.string_lookups += 1);
        }
        if let Some(&x) = cell.and_then(crate::sync::OnceLock::get) {
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|p| p.string_hits += 1);
            return Some(x);
        }
        let x = match &self.code {
            Code::Bytecode(code) => code.run(frame)?,
            #[cfg(any(test, feature = "internal-testing"))]
            Code::Tree(nodes, ir) => nodes.as_slice()[*ir].run(nodes, frame)?,
        };
        if !x.is_finite() {
            #[cfg(feature = "internal-filter-profile")]
            crate::filter_profile::update(|p| p.nonfinite_results += 1);
            return None;
        }
        if let Some(cell) = cell {
            cell.get_or_init(|| x);
        }
        Some(x)
    }
}

#[cfg(feature = "archive")]
mod wire_schema {
    use super::*;
    use crate::archive::{Corrupt, Reader, Result, Writer};
    impl<const MASK: bool> Function<MASK> {
        pub(in crate::compiler) fn save(&self, w: &mut Writer) -> Result<()> {
            match &self.code {
                Code::Bytecode(b) => w.put(b),
                #[cfg(any(test, feature = "internal-testing"))]
                Code::Tree(..) => Err(crate::archive::ArchiveError::Unsupported),
            }
        }
        pub(in crate::compiler) fn restore(r: &mut Reader<'_>, inputs: &InputLayout, len: usize) -> Result<Self> {
            let b = r.get::<bytecode::Bytecode>()?;
            b.verify::<MASK>(inputs, len).map_err(|_| Corrupt)?;
            Ok(Self { code: Code::Bytecode(b), results: tile_inputs::StringResultCache::new(inputs) })
        }
    }
}
