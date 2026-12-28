//! Canonical decomposition for the built-in collator. Calling the scalar
//! primitive directly keeps compatibility decomposition tables out of Wasm.

use alloc::vec::Vec;
use unicode_normalization::char::{canonical_combining_class as class, decompose_canonical, is_combining_mark};

// Fill one run, then read it in order. Reuse overflow storage across runs.
struct Pending<T, const N: usize> {
    inline: [T; N],
    spill: Vec<T>,
    len: usize,
    cursor: usize,
}

impl<T: Copy, const N: usize> Pending<T, N> {
    fn new(empty: T) -> Self {
        Self { inline: [empty; N], spill: Vec::new(), len: 0, cursor: 0 }
    }

    fn push(&mut self, value: T) {
        if self.len < N {
            self.inline[self.len] = value;
        } else {
            if self.len == N {
                self.spill.extend_from_slice(&self.inline);
            }
            self.spill.push(value);
        }
        self.len += 1;
    }

    fn as_mut_slice(&mut self) -> &mut [T] {
        if self.len <= N { &mut self.inline[..self.len] } else { &mut self.spill }
    }

    fn pop_front(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        let i = self.cursor;
        let value = self.as_mut_slice()[i];
        self.cursor += 1;
        if self.cursor == self.len {
            self.cursor = 0;
            self.len = 0;
            self.spill.clear();
        }
        Some(value)
    }
}

pub(super) fn is_mark(c: char) -> bool {
    !c.is_ascii() && is_combining_mark(c)
}

// Return the first scalar directly. Current canonical mappings emit at most
// three more scalars, but a longer mapping would still be handled.
pub(super) fn scalars(text: &str) -> impl Iterator<Item = char> + '_ {
    let mut input = text.chars();
    let mut tail = Pending::<_, 3>::new('\0');
    core::iter::from_fn(move || {
        if let Some(c) = tail.pop_front() {
            return Some(c);
        }
        let c = input.next()?;
        if c.is_ascii() {
            return Some(c);
        }
        let mut first = None;
        decompose_canonical(c, |d| {
            if first.is_none() {
                first = Some(d);
            } else {
                tail.push(d);
            }
        });
        first
    })
}

pub(super) fn decomposed(text: &str, accents: bool) -> impl Iterator<Item = char> + '_ {
    let mut input = scalars(text).peekable();
    let mut marks = Pending::<_, 8>::new((0, '\0'));
    core::iter::from_fn(move || {
        // Every nonzero combining class is a mark. Filtering them out makes
        // canonical ordering unobservable, including at scalar boundaries.
        if !accents {
            return input.find(|c| !is_mark(*c));
        }
        if let Some((_, c)) = marks.pop_front() {
            return Some(c);
        }
        let c = input.next()?;
        if c.is_ascii() {
            return Some(c);
        }
        let k = class(c);
        if k == 0 {
            return Some(c);
        }
        while let Some(&d) = input.peek() {
            let w = if d.is_ascii() { 0 } else { class(d) };
            if w == 0 {
                break;
            }
            if marks.len == 0 {
                marks.push((k, c));
            }
            marks.push((w, d));
            input.next();
        }
        if marks.len == 0 {
            return Some(c);
        }
        // Stable sort preserves source order among equal combining classes.
        sort_marks(marks.as_mut_slice());
        marks.pop_front().map(|p| p.1)
    })
}

// Combining runs are typically 2-4 marks; keep small runs inline and fall back
// to O(n) counting sort for adversarial runs without pulling in driftsort.
fn sort_marks(slice: &mut [(u8, char)]) {
    if slice.len() <= 32 {
        for i in 1..slice.len() {
            let item = slice[i];
            let mut j = i;
            while j > 0 && slice[j - 1].0 > item.0 {
                slice[j] = slice[j - 1];
                j -= 1;
            }
            slice[j] = item;
        }
        return;
    }
    let mut counts = [0usize; 256];
    for &(class, _) in slice.iter() {
        counts[usize::from(class)] += 1;
    }
    let mut offset = 0;
    for count in &mut counts {
        let next = offset + *count;
        *count = offset;
        offset = next;
    }
    let mut out = alloc::vec![(0u8, '\0'); slice.len()];
    for &item in slice.iter() {
        let slot = &mut counts[usize::from(item.0)];
        out[*slot] = item;
        *slot += 1;
    }
    slice.copy_from_slice(&out);
}

#[cfg(test)]
mod tests {
    use super::*;
    use unicode_normalization::UnicodeNormalization;

    fn check(text: &str) {
        assert!(decomposed(text, true).eq(text.nfd()), "{text:?}");
        let base = text.nfd().filter(|&c| !is_combining_mark(c));
        assert!(decomposed(text, false).eq(base), "{text:?}");
    }

    #[test]
    fn decomposition_and_mark_order_match_nfd() {
        for text in [
            "",
            "x\u{1f82}y각z", // Four-scalar mapping and algorithmic Hangul decomposition.
            "\u{301}a\u{308}b\u{301}",
            "a\u{301}\u{327}\u{308}b",          // Acute and diaeresis have the same class.
            "é\u{327}カ\u{3099}",               // Reorder across an input scalar boundary.
            "\u{0344}\u{0327}\u{034f}\u{0301}", // A class-zero mark stops reordering.
        ] {
            check(text);
        }
    }

    #[test]
    fn long_runs_preserve_ties_and_reset_between_runs() {
        for n in [7, 8, 9, 16, 32, 33, 257] {
            let run: alloc::string::String = ['\u{301}', '\u{327}', '\u{308}'].into_iter().cycle().take(n).collect();
            check(&format!("{run}é{run}A\u{308}B{run}"));
        }
    }

    #[test]
    fn reordering_only_moves_marks() {
        // Both base comparisons and German/Swedish tailoring rely on this
        // property of the Unicode data shipped by unicode-normalization.
        for c in (0..=char::MAX as u32).filter_map(char::from_u32) {
            assert!(class(c) == 0 || is_mark(c), "{c:?}");
        }
    }

    #[test]
    #[ignore = "exhaustive Unicode comparison, run with --release"]
    fn all_scalars_and_pairs_of_nonstarters() {
        let mut marks = Vec::new();
        for c in (0..=char::MAX as u32).filter_map(char::from_u32) {
            check(c.encode_utf8(&mut [0; 4]));
            if class(c) != 0 {
                marks.push(c);
            }
        }
        for a in &marks {
            for b in &marks {
                check(&format!("Å{a}{b}한"));
            }
        }
    }
}
