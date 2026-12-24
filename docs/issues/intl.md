---
type: Issue
title: "Optional locale support for style expressions"
status: draft
---

# Optional locale support for style expressions

Status — partially addressed (`intl-collator` via ICU4X merged in PR #38); `intl-number` remains deferred. The remaining feature names below are proposals.

The [default evaluator](../usage.md#compatibility-and-limits) approximates
string collation and uses US number separators for every locale. Keep that
build lightweight and preserve its `no_std` support. Let applications opt in
to more locale data when the improvement justifies the cost.

## Remaining scope

- `intl-number` would localize `number-format`. Check decimal, currency and
  unit formatting separately, including rounding and fallback behavior.
- `intl` would enable both `intl-collator` and `intl-number`.

On WebAssembly, compare embedded ICU4X data with the host's JavaScript
`Intl` implementation. Measure the cost of crossing the JS boundary and
reusing formatters before deciding whether to offer a host adapter.
Define how backend selection works when Cargo enables multiple features.
Keep the expression API consistent across builds.

## Checks before adoption

- Compare each configuration with the default build using the same workload.
  Record gzipped WASM size, native binary size and expression throughput.
  Separate formatter construction from repeated evaluation.
- Run the same expressions against MapLibre GL JS and the Rust evaluator.
  Count newly passing cases and regressions. Include `de-DE` decimal
  separators, Swedish ordering, Japanese locale resolution and unsupported
  locale fallback. Record the runtime and locale data versions.
- Verify the default and `--no-default-features` builds, including `archive`.
  Document which optional backends work without `std`.
- Check whether locale-dependent results can survive constant folding or
  archive restoration. If they do, defer those evaluations or invalidate
  incompatible archives when the backend, locale or data version changes.

Host script support (`is-supported-script`) is handled via
[`Environment::with_supported_script`](../usage.md#bind-the-evaluation-environment), and the UTF-16 difference in `split` with
an empty delimiter is documented in [usage](../usage.md#compatibility-and-limits).
Neither requires bundling locale data.
