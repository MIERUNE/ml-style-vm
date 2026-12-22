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
