---
type: Measurement
title: "Coverage from MapLibre integration styles"
status: stable
---

# Coverage from MapLibre integration styles

For current targets, see [typed mutations](#typed-mutations),
[style harness throughput](#style-harness-throughput) and
[generated style revisions](#generated-style-revisions).
The December 18 measurements below used raw byte mutations.

Measured 2026-12-18 on macOS arm64, Rust 1.100.1, LLVM 23 and Node 26.13.0.
The working tree was based on a8d4472 with local matcher changes.
Both targets used the same binaries for the two seed sets. The baseline
contains 559 distinct expressions and the number-format precision case.
The expanded set adds 451 distinct inputs from 1,865 Style Spec render
styles and 1,870 GL JS render and query styles, including 107 stop objects.

| Target | Baseline cov | Expanded cov | After mutations with expanded seeds |
| --- | ---: | ---: | ---: |
| expression | 4,246 | 4,573 | 5,046 at 100,000 runs |
| style | 7,006 | 7,574 | 7,867 at 20,000 runs |

The first two columns use seed replay only. The last column comes from
a separate run with a fresh writable corpus. Neither run reported a failure.
libFuzzer counts instrumented coverage points. Counts can vary across runs
and builds and do not measure agreement with JavaScript.

## Reproduction

Set LIBFUZZER as described in [development](../development.md).
Use a fresh build directory so previous mutations cannot affect the run.

```sh
export CARGO_TARGET_DIR="$(mktemp -d)"
FUZZ_MUTATOR=raw node scripts/fuzz.ts -seed=42 -runs=100000
FUZZ_MUTATOR=raw FUZZ_TARGET=style node scripts/fuzz.ts -seed=42 -runs=20000
root="$CARGO_TARGET_DIR/fuzz"
# The runner writes the original expressions first and the precision case separately.
mkdir "$root/baseline"
for i in $(seq 0 558) precision; do
    cp "$root/seeds/unique-1010/$i" "$root/baseline/"
done
for corpus in "$root/baseline" "$root/seeds/unique-1010"; do
    "$root/expression" -seed=42 -runs=0 -max_len=4096 "$corpus"
    "$root/style/style" -seed=42 -runs=0 -max_len=4096 "$corpus"
done
```

The indices and directory names above apply to the measured fixture versions.

## CI iteration counts

Measured on the same local platform with the expanded seed set. Each row
uses three fresh writable corpora. Times include seed replay and exclude
compilation and seed generation. Each column reports its own median.

| Target | Runs | Seconds | cov |
| --- | ---: | ---: | ---: |
| expression | 10,000 | 0.78 | 4,686 |
| expression | 50,000 | 0.95 | 4,959 |
| style | 2,000 | 3.50 | 7,599 |
| style | 5,000 | 5.87 | 7,690 |
| style | 10,000 | 4.89 | 7,761 |

For each seed, summing both target times gives a median of 4.36 seconds
at 10,000 and 2,000 runs and 6.10 seconds at 50,000 and 10,000 runs.
CI uses the latter counts. Timings varied with local load, especially
for style. The sample cannot establish a speed advantage for 10,000
over 5,000 runs or predict Ubuntu runner times.

Build both binaries as above and run the following in the same Bash session.
Read the wall time and the final DONE cov for each invocation.

```bash
for seed in 42 43 44; do
    for target in expression style; do
        d="$root"
        counts="10000 50000"
        if [ "$target" = style ]; then
            d="$root/style"
            counts="2000 5000 10000"
        fi
        for n in $counts; do
            out="$(mktemp -d "$root/run.XXXXXX")"
            time "$d/$target" -seed="$seed" -runs="$n" -timeout=5 -max_len=4096 \
                -rss_limit_mb=512 -dict="$d/expression.dict" -artifact_prefix="$out/" \
                "$out" "$d/seeds/unique-1010"
        done
    done
done
```

## Mixed mutations

Measured 2026-12-22 on macOS arm64 with Rust 1.100.1, LLVM 23 and Node 26.13.0.
Both harness versions used the same instrumented library from the working tree
based on `01e6564` with local VM and style changes. The baseline uses that commit's
harnesses and libFuzzer's built-in mutator. Mixed uses the revised harnesses with
JSON subtree edits and byte mutations. The table includes replay of 1,011 seeds.
Each column reports its median across random seeds 42, 43 and 44.

| Target | Harness | Runs | JSON | Lowered | Fast | cov | CPU seconds | Fast / CPU second |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| expression | Baseline | 50,000 | 4,365 | 500 | 281 | 5,085 | 0.338 | 831 |
| expression | Mixed | 20,000 | 6,427 | 1,077 | 735 | 5,308 | 0.466 | 1,594 |
| expression | Mixed | 50,000 | 15,077 | 2,249 | 1,574 | 5,491 | 0.976 | 1,629 |
| style | Baseline | 10,000 | 1,595 | 630 | 602 | 7,887 | 1.849 | 318 |
| style | Mixed | 5,000 | 2,105 | 801 | 774 | 8,194 | 1.192 | 643 |
| style | Mixed | 10,000 | 3,496 | 1,250 | 1,214 | 8,376 | 1.921 | 633 |

JSON counts inputs accepted by the harness. Lowered counts inputs that
produced a compiled program. Fast counts inputs with at least one successful
compiled dispatch, including the specialized label path. The probe reads
and resets `internal_testing::counts()` after every input.
Style can also get a hit from a fixed companion filter or a wrapped paint
expression. These numbers measure work reaching those paths. They do not
count distinct programs or establish correctness. Coverage varies with the
build and the run.

CPU time sums user and system time for the binary, excluding compilation and
seed generation. Mixed roughly doubled fast inputs per CPU second on both
targets. The same number of iterations costs more, especially for expression.
The shorter runs above gave more fast inputs and higher median coverage on
both targets than the previous full runs. CI retains the full counts and
shares one instrumented evaluator build between the tests and both targets.

## Generated style revisions

The [document target](../../fuzz/document.rs) and [property test](../../tests/document_properties.rs)
share a 12-byte input. The fuzzer zero-pads shorter nonempty inputs.
The first four bytes select parent and child counts, the zoom stop and the
global state default. Six bytes describe the layers. The last two control
parent edits and drawing order. Each child selects an existing parent,
so shrinking the input preserves valid references, including forward refs.

Each input produces a v8 GeoJSON line style with two to six layers. A single
`StyleCompiler` sees the original, an edit and the original again. The test
computes expected groups, visibility, filter matches, cap, width and gap
from the generation parameters. It checks scalar evaluation and ordered
`LayerPlan` rows below and at a zoom stop and above all minimum zooms.
The feature state cycles through missing, true, false and missing again.
It checks fresh compilation, incremental compilation, optimization and,
with `archive`, a serialized round trip. The optimizer must fold each
child's gap width and leave the second pass unchanged.

On 2026-12-22, using main at `5d51f7b` plus this target on macOS arm64
with Rust 1.100.1, LLVM 23 and Node 26.13.0, 1,024 release proptest cases
and the fixed forward-reference case passed. Starting with an empty writable
corpus and two seeds, libFuzzer completed 10,000 runs in 18 seconds with
`cov: 4355` and no mismatches. These counts include seed replay and exclude
compilation. This checks a bounded line-style model. It does not measure
rendering or JS agreement.

Set `LIBFUZZER` as in [development](../development.md#fuzzing) and run
the following from the repository root.

```sh
PROPTEST_RNG_SEED=20261222 PROPTEST_CASES=1024 \
  cargo test --locked --release --all-features --test document_properties
export CARGO_TARGET_DIR="$(mktemp -d)"
FUZZ_TARGET=document node scripts/fuzz.ts -seed=20261222 -runs=10000
FUZZ_TARGET=document node scripts/fuzz.ts "$CARGO_TARGET_DIR/fuzz/document/seeds/forward-refs"
```

## Typed mutations

Measured on 2026-12-22 with the same platform and library setup as above. Both
modes use the revised harnesses. `typed` replaces three of every four eligible
JSON edits with [type-directed edits](../../fuzz/typed.rs). The mutator uses
local operator rules so that compiling a candidate for type inference cannot
contribute to evaluator coverage. The compiler checks these rules in the
separate mutator tests.

The table gives the median of each column for seeds 42 through 48. Each
process started with the same 1,011 seed files and an empty writable corpus.
The macOS probe samples process CPU time every 32 calls, including seed
replay. It reports the first sample at or above two CPU seconds. Samples
ranged from 2.000 to 2.089 seconds. Dispatches counts every successful
compiled result. Fast counts the inputs with at least one such result.

| Target | Mode | Runs | JSON | Lowered | Fast | Dispatches | cov | ft |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| expression | mixed | 108,896 | 31,669 | 4,670 | 3,386 | 74,108 | 5,743 | 17,714 |
| expression | typed | 68,288 | 20,049 | 8,259 | 7,829 | 176,608 | 5,645 | 17,737 |
| style | mixed | 8,512 | 3,218 | 1,155 | 1,115 | 806,110 | 8,217 | 21,543 |
| style | typed | 6,464 | 2,441 | 1,234 | 1,201 | 900,064 | 8,341 | 22,619 |

Typed edits increased Fast by 2.31× for expression while covering 1.7%
fewer instrumented points (`cov`). The libFuzzer feature count (`ft`) was
similar. Style showed a smaller increase in Fast, with substantial timing
variation and contributions from fixed companion filters. In both modes,
one input can run many property and filter evaluations.

At the fixed CI counts the same campaigns reached these checkpoints.
Typed edits do more work per iteration. Over the full 200,000 expression
and 20,000 style runs, median CPU time rose from 3.46 to 4.69 seconds and
from 3.76 to 6.08 seconds respectively. All 28 runs completed without
failures. These timings exclude compilation and seed generation.

| Target | Mode | Runs | JSON | Lowered | Fast | cov |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| expression | mixed | 50,000 | 14,869 | 2,304 | 1,626 | 5,518 |
| expression | typed | 50,000 | 14,835 | 6,142 | 5,745 | 5,606 |
| style | mixed | 10,000 | 3,512 | 1,261 | 1,213 | 8,363 |
| style | typed | 10,000 | 3,447 | 1,784 | 1,739 | 8,541 |

### Reproduce the comparisons

Set `LIBFUZZER` as in [development](../development.md), then run this Bash
snippet at the repository root. It adds [counters](fuzz-counts.rs) to
temporary harness copies. Each measurement gets an empty writable corpus.
The first loop after the function reproduces the earlier mixed comparison.
Use the last `accepted` line, `DONE` coverage and Bash `time` for each run.
Compute each rate before taking its median. The final loop compares mixed
and typed. Read the `cpu_us` line and the lines for 50,000 expression or
10,000 style inputs, using the last `cov` and `ft` before each checkpoint.

```bash
set -eo pipefail
repo=$PWD
mkdir -p target
export CARGO_TARGET_DIR="$(mktemp -d "$repo/target/counts.XXXXXX")"
root="$CARGO_TARGET_DIR/fuzz"
FUZZ_TARGET=expression node scripts/fuzz.ts -runs=0
for mode in raw mixed typed; do
    dir="$CARGO_TARGET_DIR/$mode"
    mkdir -p "$dir/fuzz"
    cp fuzz/mutator.rs fuzz/typed.rs "$dir/fuzz/"
    for t in expression style; do
        if [ "$mode" = raw ]; then
            git show "01e6564:fuzz/$t.rs"
        else
            cat "fuzz/$t.rs"
        fi | sed '/^#\[unsafe(no_mangle)\]/d;s/pub unsafe extern "C" fn LLVMFuzzerTestOneInput/unsafe fn run/' > "$dir/fuzz/$t.rs"
        cat docs/measurements/fuzz-counts.rs >> "$dir/fuzz/$t.rs"
        (cd "$dir" && FUZZ_TARGET="$t" FUZZ_MUTATOR="$mode" node "$repo/scripts/fuzz.ts" "$root/seeds/unique-1010/precision")
        case "$t" in
            expression) cp "$root/expression" "$dir/" ;;
            style) cp "$root/style/style" "$dir/" ;;
        esac
    done
done

measure_fuzz() {
    out="$(mktemp -d "$CARGO_TARGET_DIR/run.XXXXXX")"
    time "$CARGO_TARGET_DIR/$1/$2" -seed="$seed" -runs="$3" -dict="$root/expression.dict" \
        -timeout=5 -max_len=4096 -rss_limit_mb=512 -artifact_prefix="$out/" "$out" "$root/seeds/unique-1010"
}
for seed in 42 43 44; do
    for mode in raw mixed; do
        measure_fuzz "$mode" expression 50000
        measure_fuzz "$mode" style 10000
    done
    measure_fuzz mixed expression 20000
    measure_fuzz mixed style 5000
done

for seed in 42 43 44 45 46 47 48; do
    modes="mixed typed"
    if (( seed % 2 )); then modes="typed mixed"; fi
    for mode in $modes; do measure_fuzz "$mode" expression 200000; done
    for mode in $modes; do measure_fuzz "$mode" style 20000; done
done
```

## Style harness throughput

Measured 2026-12-22 on macOS arm64 with Rust 1.100.1, LLVM 23 and Node 26.13.0.
Both versions used the same instrumented evaluator from `798f224` (PR #91)
and the typed mutator. The revised harness compares the serialized documents
before compiling a second style. This preserves object key order and the sign
of zero. It still optimizes twice, checks every scan output and compares every
paint property when the optimizer changes the document. Within a layer, two
properties can share a scalar result only if they share the same compiled
expression, including its default.

The table reports column medians across seeds 42 through 48. Each process
started with the same 1,011 inputs and an empty writable corpus and ran
10,000 iterations. CPU seconds include user and system time for the fuzzer,
excluding compilation and seed generation. Fast counts inputs with at least
one compiled result, including companion filters. Compute Fast per CPU second
within each run before taking the median.

| Style harness | JSON | Lowered | Fast | Dispatches | cov | ft | CPU seconds | Fast / CPU second |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Before | 3,508 | 1,849 | 1,799 | 1,443,179 | 8,784 | 24,006 | 4.979 | 371 |
| After | 3,490 | 1,822 | 1,771 | 983,205 | 8,742 | 24,439 | 3.700 | 486 |

The revised harness used less CPU time for every seed. Median time fell
25.7% and Fast per CPU second rose 31.0%. Reusing results reduced repeated
dispatches. At the fixed iteration count, median Fast fell 1.6%, coverage
points (`cov`) fell 0.5% and libFuzzer features (`ft`) rose 1.8%. Different
hit counts can change which inputs libFuzzer retains and mutates.

As a control, replaying all 1,011 seed files with `-seed=44` and five
harness calls per file took 3.836 CPU seconds before and 2.725 after.
Both runs reached 7,893 coverage points, with 474 inputs lowered and
448 producing a compiled result. This control isolates the cost of checking
the same inputs from changes in the mutation sequence.

The shared JSON mutator now moves existing subtrees into wrappers. To check
its output, run `mutate(input, 4096, seed)` in both versions for each seed
file and every odd seed from 1 through 127 with `fuzz_typed` enabled.
All 64,704 results agreed byte for byte, including 39 calls that delegated
to libFuzzer.

### Reproduce the style measurements

Use Bash with `LIBFUZZER` set as in [development](../development.md).
Run the [setup above](#reproduce-the-comparisons) through the first
`-runs=0` command and define the same `measure_fuzz` function. Then run
the following block in that shell. The two builds share the instrumented
library. The replay binaries call the harness five times for each seed and
count inputs once.

```bash
for mode in before after; do
    dir="$CARGO_TARGET_DIR/$mode"
    mkdir -p "$dir/fuzz"
    for file in style mutator typed; do
        if [ "$mode" = before ]; then
            git show "798f224:fuzz/$file.rs" > "$dir/fuzz/$file.rs"
        else
            cp "fuzz/$file.rs" "$dir/fuzz/"
        fi
    done
    sed '/^#\[unsafe(no_mangle)\]/d;s/pub unsafe extern "C" fn LLVMFuzzerTestOneInput/unsafe fn run/' \
        "$dir/fuzz/style.rs" > "$dir/harness.rs"
    for binary in style replay; do
        cat "$dir/harness.rs" > "$dir/fuzz/style.rs"
        if [ "$binary" = replay ]; then
            sed 's/let rc = unsafe/for _ in 0..4 { unsafe { run(data, size) }; } let rc = unsafe/' \
                docs/measurements/fuzz-counts.rs
        else
            cat docs/measurements/fuzz-counts.rs
        fi >> "$dir/fuzz/style.rs"
        (cd "$dir" && FUZZ_TARGET=style FUZZ_MUTATOR=typed node "$repo/scripts/fuzz.ts" "$root/seeds/unique-1010/precision")
        cp "$root/style/style" "$dir/$binary"
    done
done

for seed in 42 43 44 45 46 47 48; do
    modes="before after"
    if (( seed % 2 )); then modes="after before"; fi
    for mode in $modes; do measure_fuzz "$mode" style 10000; done
done
seed=44
for mode in after before; do measure_fuzz "$mode" replay 0; done
```
