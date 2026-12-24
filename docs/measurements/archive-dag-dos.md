---
type: Measurement
title: "Archive DAG-expansion DoS measurement, 2026-12-20"
status: stable
---

# Archive DAG-expansion DoS measurement, 2026-12-20

Measured on macOS arm64, Rust 1.100.1 (release), `ml-style-vm` at `6a1eeeb` (`features = ["archive"]`). Quantifies the DAG-sharing gap noted in [archive-and-dos-hardening.md](../issues/archive-and-dos-hardening.md) (`src/archive/codec.rs:171-218`), where `Reader::index` bounds transitive DAG **height** (`DEPTH = 192`) and record allocation **budget** (`LIMIT = 64 MiB`), but not cumulative **expanded node count**.

## 1. `Tag::Array` binary DAG (`a[0] = [null]`, `a[k] = [a[k-1], a[k-1]]`)

Each level adds 1 `Tag::Array` record (5 bytes payload) and 2 height frames, so depths up to ~90 pass both `LIMIT` and `DEPTH = 192`.

| Depth `d` | Archive size | `from_bytes` + `restore` | Expanded leaf count (`2^d`) | `Value::to_json()` time |
|---:|---:|---|---:|---:|
| 10 | 122 B | OK | 1,024 | 0.065 ms |
| 14 | 150 B | OK | 16,384 | 3.124 ms |
| 18 | 178 B | OK | 262,144 | 18.611 ms |
| 20 | 192 B | OK | 1,048,576 | 172.503 ms |
| 40 | 332 B | OK | 1.10 × 10^12 | skipped (OOM / hang) |
| 60 | 472 B | OK | 1.15 × 10^18 | skipped (OOM / hang) |

## 2. `Tag::Binding` binary DAG (`b[0] = 1.0`, `b[k] = ["+", Var(b[k-1]), Var(b[k-1])]`)

Because `Node::Var` (`src/expr/mod.rs:953`) deserializes `bound: Arc<Expr>` without requiring an enclosing `Node::Let` memoization slot (`src/expr/bindings.rs:79-83`), each `Var` reference re-evaluates `bound` recursively. Each binary level adds ~6 height frames, so binary DAGs pass `DEPTH = 192` up to `d ≈ 31` (~620 B, `2^31` evaluations), and a 10-ary `["+", ...]` DAG reaches `10^15` evaluations within `d = 15`.

| Depth `d` | Archive size | `from_bytes` + `restore` | `evaluate()` result | `evaluate()` time |
|---:|---:|---|---:|---:|
| 10 | 244 B | OK | `Number(1024.0)` | 0.031 ms |
| 15 | 334 B | OK | `Number(32768.0)` | 0.634 ms |
| 20 | 424 B | OK | `Number(1048576.0)` | 170.648 ms |
| 22 | 460 B | OK | `Number(4194304.0)` | 426.958 ms |
| 40 | 784 B | `Err(Limit)` (`height > 192`) | — | — |

## Archive decoder resolution

The tables above describe the original decoder. `src/archive/codec.rs` now
tracks the expanded weight of references and rejects records above
`MAX_WEIGHT = 262_144`. Run `cargo test --locked --features archive --lib rejects_exponential`
to check the array, object and binding cases.

## Reproduction at `6a1eeeb`

Build an archive with header `MSEA`, `version`/`schema`/`release` from `ml_style_vm::archive::format_key()`, valid `crc32fast` checksum over strings + record table + payload, and `depth` records of `Tag::Array` (`5`, `[2, 13, k-1, 13, k-1]`) or `Tag::Binding` (`4`, `Compound("+", [Var(k-1), Var(k-1)])`) referenced by one root `Tag::Expression` (`0`) record. Pass the bytes to `Expression::from_archive(Archive::from_bytes(&bytes)?)` and time `evaluate()` / `to_json()` for `depth = 10..22`.

## Structural comparison of runtime values

Run `cargo test --locked --lib value::equality` to compare independently
allocated Rust values without going through the archive decoder.

- Two depth-60 binary DAGs with identical sharing have 2^60 logical leaves.
  The comparison records 60 distinct container pairs. A separate case checks
  that a shared node paired with a different peer is compared again.
- Two chains of 16,384 arrays, objects and variable anchor collections compare
  equal with matching leaves and unequal for opposite signs of zero. The test
  retains the intermediate nodes to isolate comparison from recursive drop.
