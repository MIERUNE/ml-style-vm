---
type: Issue
title: "Optional locale support for style expressions"
status: draft
---

# Optional locale support for style expressions

The opt-in [number formatter](../usage.md#locale-sensitive-numbers) and [collator](../usage.md#locale-sensitive-comparisons) use ICU4X. Both support `no_std` with an allocator. The `intl` feature enables both. The default build retains US number formatting and lightweight comparisons.

## Remaining differences

The [comparison with Style Spec JS](../measurements/intl-number.md) found differences in 14 currency and 29 unit cases. The examples below describe the tested versions.

- Currency symbols and spacing depend on the ICU implementation and data. For example, French JPY labels can use `JP¥` where JavaScript prints `JPY`. Style precision overrides use the localized positive and negative currency patterns with the locale's decimal formatter. Some locales use different separators for monetary values.
- ICU4X exposes formatters for a subset of the sanctioned units. Other units such as `kilometer`, `celsius` and compound units retain US suffixes. Localized units can still differ in spacing, script or direction marks. Recheck these cases as the ICU4X dimension APIs evolve.
- The [collator](../measurements/intl-collator.md) uses sorting data with tailoring for selected languages. GL JS requests search collation. Locale selection and fallback can differ from a browser.

## Follow-up

Compare embedded ICU4X with a host JavaScript formatter if a Wasm caller needs browser-specific labels or a smaller binary. Measure boundary crossings and formatter reuse before introducing an adapter. Account for constant folding and archive invalidation whenever locale data changes. The archive key distinguishes the enabled backends but does not capture arbitrary dependency patch versions.

Host script support remains available through [`Environment::with_supported_script`](../usage.md#bind-the-evaluation-environment). The UTF-16 difference in `split` with an empty delimiter is documented in [usage](../usage.md#compatibility-and-limits).
