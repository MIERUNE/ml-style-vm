# Bytecode VM and allocation reduction for `text-field` expressions

Status — open.

Real-world symbol layers frequently evaluate `text-field` expressions built from
`coalesce`, `get`, `concat`, `format`, and token expansion. While
[a85a705](../measurements/let-split-text-field.md) reduced tree-evaluator
overhead for `let`/`split`/`join` pipelines, string-producing label expressions
still fall back to the tree evaluator and allocate per-feature `String` /
`Value` objects during symbol layout and glyph collection.

## Proposed scope

- Compile common string-selection and concatenation shapes (`coalesce(get(...),
  ...)`, simple `concat`, `format`, and token expansion) into the bytecode VM so
  label properties can benefit from `PropertyPlan` scans and tag-table lookups.
- Investigate an allocation-avoiding fast path for single-property lookups
  (borrowing `PropertyRef` directly when no transformation is needed) or writing
  formatted label output into a caller-reused `String` buffer.

## Checks before adoption

- Benchmark per-feature throughput on representative dense urban tiles for
  `americana`, `liberty`, and `bright`, reporting both wall-clock time and
  allocation counts.
- Verify identical output values, error messages, and error paths against the
  tree evaluator across the style corpus.
- Record gzipped WASM size and native binary size impact, keeping `no_std` and
  `archive` compatibility intact.
