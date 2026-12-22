//! Map matching filter slots to layers in drawing order.
use alloc::vec::Vec;

pub(super) fn visit_hits(matches: &[bool], mut visit: impl FnMut(usize)) {
    // Each matching byte has exactly one bit set. Skip eight misses at once.
    let (chunks, tail) = matches.as_chunks::<8>();
    for (i, chunk) in chunks.iter().enumerate() {
        let mut bits = u64::from_le_bytes(chunk.map(u8::from));
        while bits != 0 {
            visit(i * 8 + bits.trailing_zeros() as usize / 8);
            bits &= bits - 1;
        }
    }
    for (i, &hit) in tail.iter().enumerate() {
        if hit {
            visit(chunks.len() * 8 + i);
        }
    }
}

// Small groups can test slots directly. For wide groups invert the mapping once:
// one filter may select several non-adjacent layers, interleaved with unfiltered ones.
pub(super) enum LayerSelection {
    Direct(Vec<Option<usize>>),
    Indexed { always: Vec<u64>, starts: Vec<usize>, layers: Vec<usize> },
}

impl LayerSelection {
    pub(super) fn new(slots: Vec<Option<usize>>, filters: usize) -> Self {
        if filters < 16 {
            return Self::Direct(slots);
        }
        let mut always = vec![0; slots.len().div_ceil(64)];
        let mut starts = vec![0; filters + 1];
        for (row, slot) in slots.iter().enumerate() {
            if let Some(i) = slot {
                starts[*i] += 1;
            } else {
                always[row / 64] |= 1 << (row % 64);
            }
        }
        // Turn counts into exclusive ends, then fill backwards to leave start offsets.
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut layers = vec![0; starts[filters]];
        for (row, slot) in slots.into_iter().enumerate() {
            if let Some(i) = slot {
                starts[i] -= 1;
                layers[starts[i]] = row;
            }
        }
        Self::Indexed { always, starts, layers }
    }

    // A row of misses still produces output if any layer is unfiltered.
    pub(super) fn can_skip_empty(&self) -> bool {
        matches!(self, Self::Direct(slots) if slots.iter().all(Option::is_some))
    }

    pub(super) fn visit(&self, matches: &[bool], accepted: &mut Vec<u64>, mut visit: impl FnMut(usize)) {
        let (always, starts, layers) = match self {
            Self::Indexed { always, starts, layers } => (always, starts, layers),
            Self::Direct(slots) => {
                for (row, &slot) in slots.iter().enumerate() {
                    if slot.is_none_or(|i| matches[i]) {
                        visit(row);
                    }
                }
                return;
            }
        };
        accepted.clone_from(always);
        let mark = |slot: usize| {
            for &row in &layers[starts[slot]..starts[slot + 1]] {
                accepted[row / 64] |= 1 << (row % 64);
            }
        };
        visit_hits(matches, mark);
        for (i, &word) in accepted.iter().enumerate() {
            let mut bits = word;
            while bits != 0 {
                visit(i * 64 + bits.trailing_zeros() as usize);
                bits &= bits - 1;
            }
        }
    }
}
