---
type: Measurement
title: "Multi-section labels"
status: stable
---

# Multi-section labels

The [label evaluator](../../../src/compiler/label.rs) now compiles
multiple text sections with literal scales. On a synthetic four-section
label this reduced evaluation time by 56–59% on native arm64 and 69–71%
on Wasm in Node. The [probe](probe.rs) excludes filtering, shaping,
placement and drawing.

## What changed

The expression binds one field with `let`, prints it at full size and
adds a second field at a smaller scale unless the two strings are equal.
The newline and an empty text run occupy separate sections. Both stay in
the output even when the second field is absent.

- **Let** evaluates the expression through a retained scan.
- **Inline** substitutes a second `get` for the variable reference and
  evaluates the resulting expression through another scan. This control
  bypasses the binding's size limit, so it is unsuitable as a general rewrite.
- **Direct** reads each field once and builds the same four sections. It
  accepts strings, nulls and missing fields. Other inputs and oversized
  bindings fall back to the original scan.

Each process checked structural equality on 1,024 synthetic features in
both object and dictionary form before timing. The cases include different
strings, equal strings in separate allocations, non-ASCII text, missing
fields, empty strings and nulls. The check covers every section and scale.

## Integrated evaluator

The compiler accepts literal text, field reads, empty-string fallbacks
and a comparison that suppresses a duplicate of the first field. It
checks the compared keys and rejects collators and dynamic formatting.
The worker borrows strings, reuses the first section for the comparison
and returns to the tree on non-string values other than null or on a
potential binding budget overflow. The new plan changes the archive format
from version 20 to 21. Recompile cached styles from their source on a
version mismatch. Include [`archive::format_key()`](../../../src/archive/mod.rs)
in the cache key so the versions use separate entries.

On macOS arm64 with Rust 1.100.1 and release LTO, the same `let` workload
ran in six alternating pairs of fresh processes. Both binaries used
default features. The baseline used `fc0a758` and the other build added
the section evaluator. Times are medians of process medians in ns per
label. Changes are medians of paired ratios. All six pairs improved for
each input type.

| Input | Tree | Compiled sections | Change |
| --- | ---: | ---: | ---: |
| Object | 288.1 | 122.85 | −58.0% |
| Tags | 279.4 | 115.65 | −59.0% |

A [second set of six pairs](label-pairs.csv) on the same workload and
toolchain gave the following results. Both representations improved in
all six pairs again. Each change is the median of the six values of
`100 × (sections_ns / tree_ns − 1)`. These timings cover expression
evaluation only. A renderer still has to shape, place and draw the text.

| Input | Tree (ns) | Compiled sections (ns) | Change |
| --- | ---: | ---: | ---: |
| Object | 284.3 | 123.15 | −56.3% |
| Tags | 270.35 | 114.85 | −57.4% |

## Wasm evaluation

We repeated the same comparison on macOS 26.3 arm64 with Rust 1.100.1,
release LTO, `wasm32-wasip1` and Node 26.13.0. Each SIMD setting used
[six pairs of fresh processes](wasm-pairs.csv). The two revisions were
`fc0a758` and `3e93686`. Each process checked structural equality before
timing the same inputs. Module startup and compilation were outside the
timer. The units and paired calculation match the native comparison.

| SIMD | Input | Tree (ns) | Compiled sections (ns) | Change |
| --- | --- | ---: | ---: | ---: |
| Off | Object | 326.1 | 99.6 | −70.2% |
| Off | Tags | 312.95 | 94.1 | −70.1% |
| On | Object | 312.2 | 97.4 | −69.4% |
| On | Tags | 309.35 | 91.3 | −70.6% |

All six pairs improved for each input and setting. The improvement
persists with SIMD disabled. These results cover label evaluation in a
WASI process. Browser rendering and end-to-end frame time remain unmeasured
for this label workload.

## Wasm size

The two tables here measure the introduction of compiled sections in
PR #160. For the cost of the later lookup changes, see the
[follow-up comparison](#field-lookups-and-wasm-size-after-pr-160).

The release `styles` benchmark grew in both modes on the same toolchain.
These sizes include the harness. Both gzip increases exceed the
[1 KiB automatic merge threshold](../../benchmarks.md#automatic-merging).

| SIMD | Base bytes | Compiled sections | Base gzip | Compiled gzip | Gzip change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 1,729,471 | 1,743,756 | 612,924 | 615,649 | +2,725 |
| On | 1,715,993 | 1,723,285 | 610,026 | 611,191 | +1,165 |

The second comparison used fresh target directories and Apple gzip 475
with `-n -4`. It also crossed 1 KiB in both modes. Treat these deltas as
properties of the full benchmark builds. The compressed sizes vary
between builds.

| SIMD | Base bytes | Compiled sections | Base gzip | Compiled gzip | Gzip change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 1,729,471 | 1,743,756 | 612,998 | 615,629 | +2,631 |
| On | 1,715,929 | 1,723,285 | 610,045 | 611,204 | +1,159 |

## Field lookups and Wasm size after PR 160

This compares `7889c1b`, which already compiles the four sections, with
`0b8dddd`. The [compiled reader](../../../src/compiler/label/sections.rs)
looks up string fields directly in objects and tile dictionaries. The VM
also shares the code that creates a plain, single-run label across Wasm
call sites. The four-section timing exercises the reader. The size
comparison includes both changes.

Each compiled field holds its name and a 64-bit hash. For objects with
up to four fields the reader scans the entries. Larger objects use the
[saved hash](../../../src/value/object.rs) and compare names for equality.
The [tag lookup](../../../src/expr/feature.rs) keeps the last valid pair
for each key. Missing and null values produce empty text. Other
non-string fields still fall back to the tree. The
[tests](../../../tests/text_field.rs) cover numeric and boolean fields,
duplicate keys, invalid tag indices and feature ranges.

The archive stores just the field name and rebuilds the hash when loading.
The wire version stays at 21. The source fingerprint in
`archive::format_key()` changes, so existing caches need rebuilding.

### Label evaluation

The [paired timings](field-lookups.csv) use the same 1,024 features and
four-section expression. Width 0 preserves the original mix of one and
two fields. Widths 4, 5 and 12 put unrelated numeric fields before the
label keys, padding each feature to the specified size. That places the
selected keys at the end of the object and near the start of the reverse
tag scan.

The native probe measures elapsed time. The [Node runner](thread-clock.mjs)
measures calling-thread CPU time for Wasm to limit the effect of other
processes on the same host. It supplies the sum of user and system time
for the WASI monotonic clock. Compare each cell with the same input and
engine. These CPU times cannot be compared directly to the earlier Wasm
elapsed times.

Each cell shows the median paired change across six fresh process pairs,
`100 × (after_ns / before_ns − 1)`. A negative number means less time
spent evaluating a label. These timings exclude shaping and drawing.

| Engine | Input | 1–2 fields | 4 | 5 | 12 |
| --- | --- | ---: | ---: | ---: | ---: |
| Native | Object | −12.1% | −15.7% | −14.2% | −13.7% |
| Native | Tags | −2.0% | −3.0% | −1.0% | +0.1% |
| Wasm, SIMD off | Object | −11.3% | −14.5% | −2.9% | −3.6% |
| Wasm, SIMD off | Tags | −1.2% | −4.3% | +1.0% | −0.7% |
| Wasm, SIMD on | Object | −13.3% | −16.4% | −6.3% | −5.3% |
| Wasm, SIMD on | Tags | −0.6% | −5.4% | +1.2% | +0.4% |

Objects took less time in 71 of 72 pairs. Median savings ranged from
12.1% to 15.7% on native arm64 and from 2.9% to 16.4% on Wasm. Tag
results were mixed. With five fields, Wasm took 1.0% more time with SIMD
off and 1.2% more with SIMD on. Field order, name lengths and the number
of missing keys can affect the cost of a lookup. The probe uses short
names and does not establish a universal cutoff for scanning.

### Wasm benchmark size

The `styles` benchmark shrank in both builds. These are full artifacts
including the harness, built with Rust 1.100.1 and compressed with Apple
gzip 475 at `-n -4`. Compiler and compressor differences can affect the
results in CI.

| SIMD | Base bytes | New bytes | Base gzip | New gzip | Gzip change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Off | 1,743,756 | 1,732,519 | 615,629 | 611,334 | −4,295 |
| On | 1,723,285 | 1,718,820 | 611,204 | 609,568 | −1,636 |

## Match compilation

The following measurements cover the parser change in isolation against
`fc0a758`. Running the probes on a newer checkout also includes intervening
changes to the library.

The [parser](../../../src/parse/branches.rs) collects borrowed strings or
safe integers in a single vector with their original arm numbers. It
keeps increasing keys, reverses decreasing keys and moves a single late
key into place when possible. Other inputs take at most O(n log n) key
comparisons. Wasm uses heap sort for numbers to save space. Strings use
`sort_unstable` on both targets because heap sort made large shuffled
string tables slower in the Wasm probe.

The parser stops collecting at the first invalid label. Sorting the valid
prefix by key and arm places duplicates next to one another. The smallest
arm number of any second occurrence identifies the first duplicate in
source order. Parsing outputs only up to the first bad arm preserves
[error precedence](../../../tests/match_labels.rs). An invalid output
early in a long expression can now incur work on later labels.

The [native probe](matches.rs) times compilation and destruction of one
`match` expression, excluding input generation. Each process takes the
median of 11 rounds after five warmups. Each round compiles the input
`1 + floor(8192 / keys)` times. The table shows median time changes over
20 alternating process pairs against `fc0a758` on macOS arm64 with
Rust 1.100.1, default features and release LTO.

- **Last** moves the smallest key to the end.
- **Mixed** takes key `(5i + 3) mod keys` at each index `i`.
- **Shuffle** uses a fixed Fisher–Yates permutation in one arm.
- **Multi** splits that permutation into up to 16 arms with distinct outputs.

| Keys | Type | Sorted | Reverse | Last | Mixed | Shuffle | Multi |
| ---: | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 12 | Number | −9.2% | −25.2% | −23.2% | −22.2% | −20.5% | −9.2% |
| 12 | String | −4.1% | −15.7% | −15.9% | −12.2% | −5.7% | −1.6% |
| 96 | Number | −34.1% | −63.4% | −51.5% | −46.0% | −47.3% | −33.1% |
| 96 | String | −11.6% | −30.3% | −26.4% | −13.8% | −16.6% | −12.0% |
| 4,096 | Number | −49.4% | −84.2% | −70.1% | −63.7% | −68.8% | −69.2% |
| 4,096 | String | −18.7% | −58.0% | −41.6% | −35.1% | −45.3% | −43.9% |

At 4,096 keys, all 20 pairs improved for every order and both types.
The 12-key multi-arm string case improved in 12 of 20 pairs. Its small
median change is inconclusive.

The previous prototype switched from a vector to a tree after the second
out-of-order key. A separate 20-pair comparison against that prototype
showed 62.6% lower compilation time for 4,096 mixed numeric keys and
36.7% lower time for mixed strings. All 20 pairs improved for each type.
These timings measure compilation separately from per-feature evaluation.

## Wasm style parsing

The [Node.js probe](matches.mjs) runs the [styles benchmark](../../../benches/styles.rs)
on two synthetic fill layers, each with 4,096 keys in a `fill-opacity`
expression. It measures `Style::parse_lenient` on an already decoded style.
JSON decoding, cloning the input and evaluating the resulting layers are
outside the timer.

Each fresh Wasm instance reports the median of nine parses after one warmup.
The percentages below are median changes relative to `fc0a758` across 15
alternating pairs after four warmup pairs on Node.js 26.13.0.

| SIMD | Type | Sorted | Mixed | Shuffle | Multi |
| --- | --- | ---: | ---: | ---: | ---: |
| Off | Number | −7.7% | −3.0% | −7.0% | −6.5% |
| Off | String | −12.2% | −49.7% | −53.2% | −51.1% |
| On | Number | −7.8% | −10.6% | −12.9% | −9.8% |
| On | String | −7.5% | −49.9% | −53.5% | −53.3% |

Compared directly with the previous tree prototype, mixed inputs took
20.6% less time for numbers and 41.9% less for strings without SIMD. With
SIMD the reductions were 20.8% and 35.4%. All 15 pairs improved in each
of those four comparisons. Only the comparisons against the Git baseline
can be reproduced from the current checkout.

## Original experiment

Measured on 2026-12-23, macOS arm64, Rust 1.100.1, library revision
`fc0a758`, default features and release LTO. Times are nanoseconds per
label. Each cell is the median of three process medians.

| Input | Let | Inline | Inline change | Direct | Direct change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Object | 268.6 | 242.9 | −10.0% | 105.5 | −60.3% |
| Tags | 281.7 | 235.0 | −11.0% | 108.6 | −58.9% |

The probe rotates method order for 12 warmup and 39 measured rounds,
each with 16 passes over the rows. Changes use paired ratios within
rounds before taking medians. Timings include setting the feature and
dropping the result. Compilation and scan construction are outside the timer.

The direct control knows the expression shape in advance. The integrated
comparison measures the library's scan on both revisions, using only the
`let` rows. Both `let` and `inline` now select the compiled plan.

## Reproduction

Run the setup and your chosen comparison in the same shell from the
repository root with Cargo dependencies cached. The baseline uses the
library and lockfile from `fc0a758`. No style or tile files are needed.

```sh
set -eu
work=$(mktemp -d)
git archive --prefix=baseline/ fc0a758 | tar -xf - -C "$work"
build_label_probe() {
    mkdir "$work/$1"
    cp "$2/Cargo.lock" "$work/$1/"
    cat > "$work/$1/Cargo.toml" <<EOF
[package]
name = "label-probe"
version = "0.0.0"
edition = "2024"

[[bin]]
name = "label-probe"
path = "$PWD/docs/measurements/multi-section-labels/probe.rs"

[[bin]]
name = "match-probe"
path = "$PWD/docs/measurements/multi-section-labels/matches.rs"

[dependencies]
ml-style-vm = { path = "$2" }
serde_json = "1"

[profile.release]
lto = true
EOF
    cargo build --offline --release --manifest-path "$work/$1/Cargo.toml" \
        --target-dir "$work/$1/target"
}
build_label_probe base "$work/baseline"
```

For the [original experiment](#original-experiment), run only the baseline
and take the median of the three values in each column.

```sh
for run in 1 2 3; do "$work/base/target/release/label-probe"; done
```

For the [integrated evaluator](#integrated-evaluator), build the same probe
against the current working tree, including local edits. Alternate the
order of the two binaries and compare the `let` rows within each pair.

```sh
build_label_probe head "$PWD"
for pair in 1 2 3 4 5 6; do
    if [ $((pair % 2)) = 1 ]; then set -- base head; else set -- head base; fi
    for side in "$@"; do
        echo "$pair $side"
        "$work/$side/target/release/label-probe"
    done
done
```

For [Wasm evaluation](#wasm-evaluation), use the two Cargo manifests
from the integrated comparison above and install the `wasm32-wasip1`
target. Compare the `let` rows of each pair within one SIMD setting.

```sh
cat > "$work/run.mjs" <<'EOF'
import { WASI } from 'node:wasi';
import { readFileSync } from 'node:fs';
const wasi = new WASI({version: 'preview1', args: ['label-probe']});
const module = new WebAssembly.Module(readFileSync(process.argv[2]));
process.exitCode = wasi.start(new WebAssembly.Instance(module, wasi.getImportObject()));
EOF
for mode in +simd128 -simd128; do
    for side in base head; do
        RUSTFLAGS="-C target-feature=$mode" cargo build --offline --locked \
            --release --target wasm32-wasip1 --manifest-path "$work/$side/Cargo.toml" \
            --target-dir "$work/$side$mode"
    done
done
run_wasm_pair() {
    for side in "$3" "$4"; do
        echo "$1 $2 $side"
        node --no-liftoff --no-wasm-lazy-compilation "$work/run.mjs" \
            "$work/$side$2/wasm32-wasip1/release/label-probe.wasm"
    done
}
for pair in 1 2 3 4 5 6; do
    if [ $((pair % 2)) = 1 ]; then
        run_wasm_pair "$pair" +simd128 base head
        run_wasm_pair "$pair" -simd128 base head
    else
        run_wasm_pair "$pair" -simd128 head base
        run_wasm_pair "$pair" +simd128 head base
    fi
done
```

For the [Wasm size comparison](#wasm-size), use the same baseline directory,
the `wasm32-unknown-unknown` target and `jq`. Each build prints raw and
gzip-compressed bytes.

```sh
for source_dir in "$work/baseline" "$PWD"; do
    for mode in -simd128 +simd128; do
        artifact=$(cd "$source_dir" && RUSTFLAGS="-C target-feature=$mode" \
            cargo build --offline --locked --release --target wasm32-unknown-unknown \
                --bench styles --message-format=json |
            jq -r 'select(.reason=="compiler-artifact" and .target.name=="styles" and .executable!=null) | .executable')
        echo "$source_dir $mode"
        wc -c < "$artifact"
        gzip -n -4 -c "$artifact" | wc -c
    done
done
```

For the [field lookup comparison](#field-lookups-and-wasm-size-after-pr-160),
use Rust 1.100.1 and Node 26.13.0 on macOS arm64. Run the setup with
`7889c1b` in place of `fc0a758`. Extract the second library revision and
build the head probe with the commands below, then run the WASI build
loop above. Both sides use the same `probe.rs` from this directory.

```sh
git archive --prefix=updated/ 0b8dddd | tar -xf - -C "$work"
build_label_probe head "$work/updated"
```

An optional argument to the probe sets the number of fields. Zero
retains the original workload.

```sh
runner=docs/measurements/multi-section-labels/thread-clock.mjs
run_widths() {
    for mode in "$@"; do
        for width in 0 4 5 12; do
            if [ $((pair % 2)) = 1 ]; then set -- base head; else set -- head base; fi
            for side in "$@"; do
                echo "$pair $mode $width $side"
                if [ "$mode" = native ]; then
                    "$work/$side/target/release/label-probe" "$width"
                else
                    node --no-liftoff --no-wasm-lazy-compilation "$runner" \
                        "$work/$side$mode/wasm32-wasip1/release/label-probe.wasm" "$width"
                fi
            done
        done
    done
}
for pair in 1 2 3 4 5 6; do
    case $((pair % 3)) in
        1) run_widths native -simd128 +simd128 ;;
        2) run_widths -simd128 +simd128 native ;;
        0) run_widths +simd128 native -simd128 ;;
    esac
done
```

Record the `let` row for each input type. For binary sizes, use the size
loop above with `"$work/updated"` in place of `"$PWD"`. Set
`ML_STYLE_BENCH_SAMPLE=1` for Cargo and build both `--bench styles` and
`--bench evaluate`. Keep separate target directories for each revision.
Measure only the `styles` artifact.

For [match compilation](#match-compilation), start with a fresh run of the
setup at the top of this section using `fc0a758`. Compare the last column
(nanoseconds per expression) for the same type, size and order within each
pair. Take the median of the 20 percentage changes.

```sh
if [ ! -x "$work/head/target/release/match-probe" ]; then build_label_probe head "$PWD"; fi
for pair in $(seq 1 20); do
    if [ $((pair % 2)) = 1 ]; then set -- base head; else set -- head base; fi
    for side in "$@"; do
        echo "$pair $side"
        "$work/$side/target/release/match-probe"
    done
done
```

For the [Wasm style parsing comparison](#wasm-style-parsing), use the original `fc0a758` baseline directory,
the `wasm32-unknown-unknown` target and `jq`. Each build prints raw and
gzip-compressed bytes. Save each artifact for the [style parse
comparison](#wasm-style-parsing) with Node.js.

```sh
for side in base head; do
    if [ "$side" = base ]; then source_dir="$work/baseline"; else source_dir="$PWD"; fi
    for mode in -simd128 +simd128; do
        artifact=$(cd "$source_dir" && RUSTFLAGS="-C target-feature=$mode" \
            cargo build --offline --locked --release --target wasm32-unknown-unknown \
                --target-dir "$work/wasm/$side" --bench styles --message-format=json |
            jq -r 'select(.reason=="compiler-artifact" and .target.name=="styles" and .executable!=null) | .executable')
        echo "$side $mode"
        wc -c < "$artifact"
        gzip -n -4 -c "$artifact" | wc -c
        cp "$artifact" "$work/$side$mode.wasm"
    done
done
for mode in -simd128 +simd128; do
    node docs/measurements/multi-section-labels/matches.mjs "$work/base$mode.wasm" "$work/head$mode.wasm"
done
```

## Reusing section output across features

A scan can refill the previous label while it owns that label exclusively.
Retaining an output or caching a row keeps the old value intact and can
prevent reuse. The probe drops each result before advancing to the next
feature. It measures neither retained outputs nor rendering.

For the [integrated evaluator](#integrated-evaluator) comparison, follow
[reproduction](#reproduction) with `a8be1e8` in place of `fc0a758`. Use
the default width and compare the `let` rows. On 2026-12-23, macOS arm64,
Rust 1.100.1, release LTO, six alternating pairs of fresh processes
gave the following times in ns per label. Each number is the median
reported by one process.

| Pair | Object before | Object reuse | Tags before | Tags reuse |
| --- | ---: | ---: | ---: | ---: |
| 1 | 96.8 | 32.4 | 99.4 | 33.4 |
| 2 | 94.8 | 32.3 | 97.5 | 33.4 |
| 3 | 98.9 | 31.5 | 98.3 | 32.3 |
| 4 | 94.5 | 31.6 | 96.3 | 32.3 |
| 5 | 100.2 | 31.6 | 97.0 | 32.6 |
| 6 | 95.1 | 31.6 | 97.3 | 33.1 |

Run `cargo test --locked --test allocations multi_section_scan -- --nocapture`
to check the separate two-field workload. It made zero allocation requests
over 10,000 calls after warmup. Longer strings can still grow the buffers.

## Colored sections and typed selection

Archive version 23 stores literal text colors and section conversions.
The compiler can follow up to eight nested selectors using zoom steps,
property presence tests and typed matches on a property. It consults the
original match table and keeps the compiled outputs in source order.
Unsupported formatting and failed conversions fall back to the tree.

The `format_sections` benchmark formats a class, a colored separator and
a numeric rank converted to text. It checks structural equality on 8,192
synthetic features and verifies the backend counts. Each timing is the
median of nine rounds of 393,216 direct evaluations after one warmup.
It includes dropping the result. It excludes scan reuse and drawing.

Run `cargo bench --locked --bench evaluate --features internal-testing`
and compare the `format_sections` rows. These preliminary results were
recorded on macOS arm64 with Rust 1.100.1 on 2026-12-23, with this label
change applied to `a6f37ee` before integrating the parallel color VM
changes from PR 169. Other builds ran concurrently. Timings are in ns
per evaluation.

| Input | Tree | Compiled |
| --- | ---: | ---: |
| Object | 256.43 | 136.70 |
| Tags | 336.35 | 209.33 |

For the selection and archive checks, run
`cargo test --locked --features archive,internal-verify-vm --test text_field --test archive`.
The cases include signed zero, numeric strings, skipped image lookups,
zoom boundaries and a conversion error followed by another successful row.
