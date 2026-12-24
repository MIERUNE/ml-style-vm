---
type: Measurement
title: "CSS keyword lookup"
status: stable
---

# CSS keyword lookup

Local experiment on 2026-12-19, macOS arm64, Rust 1.100.1, a8d4472.
Only the 148 lowercase entries of `src/color/named.rs` were measured.
The CSS parser handles transparent, case folding and functional colors separately.

| Lookup | Native object bytes | WASM bytes | gzip bytes | Six common hits, ns | Random hits, ns |
| --- | ---: | ---: | ---: | ---: | ---: |
| Rust match | 7300 | 6180 | 2730 | 2.11 | 11.12 |
| Double-array trie | 4840 | 4932 | 3784 | 4.54 | 9.49 |
| Perfect hash | 2616 | 2742 | 1929 | 5.20 | 11.20 |

These isolated modules include a lookup wrapper. Whole application sizes and
end-to-end parse times may change differently. Timing uses native execution.

## Adopted implementation

The production lookup packs names, offsets, RGB values and slot indices into
one static table during Rust constant evaluation. The compiler rejects
collisions. The final wrapper measured 2,596 native bytes and 2,742 WASM
bytes (1,927 gzipped). In a repeat run, the six common hits took 4.22 ns
against 1.80 ns for match. Random hits took 9.33 ns against 10.45 ns.
The choice favors binary size. No parser-wide speedup was established.

## Reproduction

Use the match arms from `git show a8d4472:src/color/named.rs` as the
baseline and the following layouts in source order.

- For the double array, enumerate all 898 prefixes including the empty
  prefix. Assign root slot 1 and reserve 0. Insert keys in source order,
  assigning letters 1 through 26 and terminator 0. Process parents by
  descending child count, breaking ties by insertion order. Choose the lowest
  positive base with all child slots free. Store parent slot in CHECK and
  base or terminal RGB index in BASE. Both arrays have 1047 u16 entries.
  Reject non-lowercase letters before traversing. Use checked slice get.
- For the hash, combine first two and last two bytes as a little-endian u32.
  XOR with length times 0x9e3779b9 and multiply by 0x9e3779b1, wrapping
  at 32 bits. Let h be the top 16 bits. Group keys by h >> 11. For each
  bucket in descending size then ascending index, choose the smallest u8
  displacement D for which (h & 255) XOR D gives unused, distinct slots.
  Store an RGB index or 255 in each of 256 slots. Confirm hits by comparing
  the entire candidate against the concatenated names using 149 u16 offsets.
  A hash hit alone cannot validate an unknown string.
- Both candidates reject lengths outside 3 through 20 and use a 444-byte
  RGB array. Compare against match on all keys, proper prefixes, every
  single-letter substitution and malformed inputs.

Compile separately with a public, unmangled, non-inlined Rust lookup
wrapper, edition 2024, -O and -Cpanic=abort. Use --crate-type=lib
--emit=obj and llvm-size for native. For WASM use --crate-type=cdylib
--target wasm32-unknown-unknown -Cstrip=symbols and count bytes before
and after gzip -nc. For timing, link the three modules with distinct Rust
symbol names, black-box inputs and outputs, and take the median of nine
passes of approximately one million lookups per workload. Cycle through
red, white, black, blue, gray and green for common hits. For random hits,
start a u32 at 42, update with 1664525x + 1013904223 modulo 2^32, and
swap each keyword in turn with the updated state modulo 148. Use the
next 32768 states shifted right eight bits modulo 148 as indices into
that permutation. Repeat this sequence for each pass.

## Regenerating the displacement constants

Run this Python 3 snippet from the repository root if the keyword list changes.
It prints the values of DISPLACEMENT in bucket order. If no displacement
fits, revise the hash or bucket count and rerun the equivalence tests.

```python
from pathlib import Path
import re

groups = [[] for _ in range(32)]
source = Path("src/color/named.rs").read_text()
for name in re.findall(r'\("([a-z]+)", \[', source):
    ends = int.from_bytes((name[:2] + name[-2:]).encode(), "little")
    h = ((ends ^ (len(name) * 0x9e3779b9)) * 0x9e3779b1 & 0xffffffff) >> 16
    groups[h >> 11].append(h & 255)
used = set()
values = [0] * len(groups)
for i in sorted(range(len(groups)), key=lambda i: -len(groups[i])):
    for d in range(256):
        slots = {low ^ d for low in groups[i]}
        if len(slots) == len(groups[i]) and slots.isdisjoint(used):
            used.update(slots)
            values[i] = d
            break
    else:
        raise ValueError(f"No displacement for bucket {i}")
print(values)
```
