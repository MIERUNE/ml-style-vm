---
type: Measurement
title: Wasm size and editor startup
status: stable
---

# Wasm size and editor startup

Measured on 2026-12-29 on macOS arm64 with Rust 1.100.1 and Node 26.13.0. The baseline was `91c4ee9` and the candidate was `bd03cdb`. Both builds used SIMD128, the same features and speed optimization. The change avoids sorting temporary vectors when building maps, shares JSON hashing, keeps diagnostic construction out of line on Wasm and serializes inherited layer fields directly from their source declarations.

## Linked size

All sizes are bytes after removing custom sections. The last column uses macOS `gzip -cn9`. Each row measures a complete module. Link-time optimization and the host's choice of entry points affect the savings.

| Module | Before | After | gzip before | gzip after | gzip delta |
| --- | ---: | ---: | ---: | ---: | ---: |
| VM styles benchmark | 1,502,833 | 1,465,685 | 534,113 | 522,640 | −11,473 |
| Validation and editor probe | 1,303,282 | 1,241,354 | 473,731 | 452,114 | −21,617 |
| ml2drender at `89af569` | 5,088,329 | 5,031,940 | 1,867,845 | 1,847,555 | −20,290 |

In the renderer, switching four map constructions to direct insertion saved 7,144 compressed bytes. Keeping validation diagnostics out of line saved another 3,966 bytes. Using the VM's existing JSON hash for legacy stop labels and zoom bounds saved a further 4,484 bytes while preserving the original equality checks. The last 4,696 bytes came from the remaining changes together. These differences depend on the order of the builds in this series.

## Startup

The [Rust probe](init_probe.rs) parses JSON bytes and either validates the style or calls `Style::parse_lenient_with_editor`. The [Node driver](init-probe.mjs) copies input once, warms up for ten pairs and takes 51 paired thread CPU samples of three calls each. The table gives the median of six process medians with module order reversed in three processes. Negative values mean less CPU time. Small differences varied across processes.

| Input | Validation | Editor initialization |
| --- | ---: | ---: |
| Bright v9, 99 layers including 27 references | −1.8% | −2.8% |
| 256 lines and 256 references | −5.0% | −13.4% |
| 512 layers reading global state | 0.0% | −0.5% |

Direct insertion into a tree for reference lookup slowed the reference-heavy case. The final lookup uses the VM's hash map, allocated only for styles with references. It resolves the last definition for duplicate IDs and leaves declaration order to the layer list. At `bd03cdb`, state readers and source-layer ID mappings still used ordered maps.

## Reproduction

Use fresh directories for both VM revisions. In each directory copy the same probe into `examples/init_probe.rs` and build the two modules.

```sh
RUSTFLAGS='-C target-feature=+simd128' cargo build --locked --release --target wasm32-unknown-unknown --bench styles --example init_probe
```

Find `styles-*.wasm` and `examples/init_probe.wasm` under `target/wasm32-unknown-unknown/release`. Strip all custom sections before measuring file length and gzip size. Pass the two probe files to the driver and repeat with their order reversed.

```sh
node docs/measurements/layer-edits/init-probe.mjs "$BRIGHT_V9_JSON" "$BASE_PROBE" "$HEAD_PROBE"
```

For the renderer comparison, use the same renderer checkout and set `VM` to each VM directory in turn. Both builds used a local Cargo patch, so the baseline can differ slightly from a registry build. The renderer's wasm profile uses fat LTO and one codegen unit.

```sh
RUSTFLAGS='-C target-feature=+simd128' cargo rustc -p ml2drender-wasm --target wasm32-unknown-unknown --profile wasm --config "patch.crates-io.ml-style-vm.path='$VM'" -- -C link-arg=--compress-relocations -C link-arg=--keep-section=name
```

## Renderer checks

Both orders of the paired benchmark reported identical RGBA for all ten selected cases. Bright z14–17 over 340 XYZ tiles took 0.0% and 0.3% less CPU time in the two runs (nine pairs each). The 20-tile test that creates a new renderer per tile changed by +0.4% and −0.1%. For single views, one of the 31-pair runs showed a 7.9% slowdown on Bright z14. Four more processes with 51 pairs each and alternating module order gave −1.5% to +1.6% for that view and −1.4% to +1.1% for 10,000 GeoJSON labels. All percentages use the baseline as denominator. The machine ran other workloads, so these measurements cannot rule out a small regression.

Run from the renderer directory with its public render fixtures available. Swap the two module arguments to reverse the comparison, and take the reciprocal of the resulting ratio.

```sh
node scripts/bench.ts "base=.:$BASE" "head=.:$HEAD" --paired --thread-cpu --retry-samples 0 --report-only --samples 31 --filter '^bright z14$|^bright z14, cold start|^bright z15$|^bright z16.5 bearing 17°$|^GeoJSON 10k labels$|^GeoJSON lines, 8 layers$|^GeoJSON 1024 icons$|340 XYZ|20 XYZ'
node scripts/bench.ts "base=.:$BASE" "head=.:$HEAD" --paired --thread-cpu --retry-samples 0 --report-only --samples 51 --filter '^bright z14$|^GeoJSON 10k labels$|^GeoJSON 1024 icons$'
node scripts/bench.ts "base=.:$BASE" "head=.:$HEAD" --paired --thread-cpu --retry-samples 0 --report-only --samples 31 --tiles 64 --pixels
```

The 64-tile comparisons also reported identical pixels for Bright z18 and the repeated GeoJSON line grid. The line grid took 1.0–1.5% longer in three 31-pair runs. Repeating just that grid with `--samples 51 --filter 'GeoJSON lines'` gave +0.6% and −1.4%. This is the least conclusive case for a one-percent performance budget.

## Follow-up on editor indexes

Compared `2e287af` with `3665504` using the same toolchain and [renderer build](https://github.com/MIERUNE/ml2drender/blob/89af569/docs/measurements/integration/renderer-wasm-size.md). The temporary membership table only looks up and replaces IDs. It now uses the VM hash map. Pending edits, compiler input and default declarations still use ordered maps to preserve diagnostic and change order.

The state reader index stores just the layers with dependencies or incomplete inputs. A second vector maps each layer index through the highest reader to its position in that list. Removing a reader moves the last entry into its slot and repairs the moved entry's index. Reordering remaps the list and rebuilds the index in place. Staging still sorts and deduplicates the published changes. The slot vector costs four bytes per element on wasm32, excluding spare capacity. A single reader at the end of a large style can therefore cost more memory than a tree. Styles that never have a reader allocate neither vector.

| Membership / readers | Renderer bytes | Renderer gzip | Reader probe gzip |
| --- | ---: | ---: | ---: |
| Two ordered maps | 5,031,940 | 1,847,555 | 455,654 |
| Hash map / ordered map | 5,029,855 | 1,846,872 | 456,438 |
| Two hash maps | 5,020,861 | 1,843,414 | 450,974 |
| Hash map / sorted vector | 5,022,984 | 1,844,262 | 456,505 |
| Hash map / reader list with slots | 5,017,713 | 1,842,960 | 453,505 |

The reader probe and the renderer rank the candidates differently. The linked renderer saved another 4,595 compressed bytes, bringing the reduction from `91c4ee9` to 24,885 bytes. The probe exercises the editor alone.

### Editing 512 layers

Each layer has a distinct filter. The first reader uses one state key and the remaining readers share another. Times are medians of six process medians in microseconds per operation. The last column summarizes paired time ratios, so it can differ from the ratio of the displayed medians.

| Readers | Operation | Ordered maps | Reader list with slots | Paired change |
| ---: | --- | ---: | ---: | ---: |
| 0 | Create editor | 1,310.50 | 1,305.75 | −1.0% |
| 8 | Update one reader | 4.54 | 5.14 | +12.3% |
| 8 | Update seven readers | 21.75 | 20.50 | −4.8% |
| 8 | Move first layer to end and back | 9.46 | 9.17 | −3.7% |
| 512 | Create editor | 1,437.25 | 1,427.75 | −1.0% |
| 512 | Update one reader | 10.51 | 8.81 | −15.5% |
| 512 | Update 511 readers | 1,156.25 | 1,138.00 | −1.2% |
| 512 | Move first layer to end and back | 34.08 | 10.25 | −70.1% |
| 512 | Insert or remove a leading layer | 32.95 | 13.25 | −59.4% |
| 512 | Toggle 128 dependencies in one batch | 656.50 | 640.00 | −2.4% |

The two-hash-map version took 7.3% longer to update 511 readers. The sorted vector used binary search and shifted the tail at each insertion or removal. It took 3.8% longer than its paired baseline to toggle 128 dependencies. A separate test using a boxed entry per reader in a layer-indexed array scanned even the empty slots and took 20.1% longer to update one of eight readers.

The small update regression varied with the sequence of editor setups. Running only the single-key operation with 0, 8 and 512 readers and 200 warmup batches gave +19.2% for eight readers. Sweeping 1, 2, 4, 7, 8, 9, 16, 24, 32, 64, 128, 256 and 512 readers with 55 warmups gave +0.9% at eight readers across three processes. The difference is under a microsecond at eight readers in both runs. The cause remains uncertain.

### Reproducing the reader probe

Copy [reader_probe.rs](reader_probe.rs) to `examples/reader_probe.rs` in each fresh VM checkout. Keep Cargo target directories separate and check that the two modules differ. Strip custom sections as above for size comparisons. The [driver](reader-probe.mjs) checks the layer or affected counts, warms up for ten batches, rotates invocation order and reports 51 paired thread CPU samples per case. The editor tests independently compare the index against freshly compiled layers after edit sequences.

```sh
RUSTFLAGS='-C target-feature=+simd128' cargo build --locked --release --target wasm32-unknown-unknown --example reader_probe
node docs/measurements/layer-edits/reader-probe.mjs "$TREE_PROBE" "$SLOTS_PROBE"
```

Use the same driver for six processes with the baseline first and all permutations of three candidates. The slots run included the membership-only and two-hash-map builds. To reproduce these controls from `2e287af`, take only the change to `membership.rs` from `3665504`, then also switch the reader field and initializer to the VM hash map for the second control. For the sorted-vector trial, replace the slots candidate with a vector of index and key pairs, update it by binary search, and sort by index after remapping.

### Renderer check for the index change

The two 31-sample runs above, repeated with `2e287af` and `3665504`, produced identical pixels in all ten cases in both module orders. Both modules peaked at 18.4 MiB. Bright over 340 XYZ tiles changed by +0.3% and 0.0%. Bright with a fresh renderer for each of 20 tiles changed by −2.1% and about −1.0%. The individual views varied more. In particular the eight-layer GeoJSON line case changed by +0.2% and about +4.4% after accounting for the reversed order.

Running just that case with `--filter '^GeoJSON lines, 8 layers$'` gave −0.8% to +3.8% over four processes with `--samples 101`. Six more processes with `--samples 201`, alternating order starting with the candidate first, gave approximately +3.4%, +1.9%, −0.9%, +1.9%, −0.7% and +1.1% in candidate time relative to baseline. Pixels matched throughout. The median of these six paired estimates is +1.5%. The harness renders new tiles on an existing renderer. These timings do not isolate editor work or establish the cause, and the result does not clear a one-percent slowdown budget.

### Does the editor run in the eight-layer line benchmark?

The [renderer harness at 89af569](https://github.com/MIERUNE/ml2drender/blob/89af569/scripts/bench.ts) creates 1,500 GeoJSON lines split across eight filtered layers. The first draw creates the editor and calls `Readers::update` eight times. The two warmups and the next ten draws made zero calls to that function, the membership functions, the edit batch compiler, the commit step or the style compiler. The editor index change therefore adds no repeated reader maintenance to this case.

For this check only, add an exported mutable i32 global initialized to zero per defined function in each import-free module. Increment the corresponding global immediately after the local declarations of each function. Read the counters after initialization and after draws 1, 3 and 13, checking each image against the first baseline image. Match function numbers to the name section from the unstripped build. Both ten-draw intervals entered 175 distinct functions 1,067,650 times in total. Matching by body length and call count, with normalized Rust names to break ties, gave the same sequences of Wasm opcodes. Operands differed, including call targets by index, constants and field offsets. This comparison cannot establish identical native code placement or memory access costs.

Timing used the original uninstrumented modules. A separate driver shared one transpiled host API between the two renderers. It alternated order per pair, timed each draw with `process.threadCpuUsage()`, and reversed module order in half the processes. The control loaded the same code twice, appending a custom section to one copy so the modules had distinct bytes. The table gives the median of process-level paired changes for the candidate relative to baseline and the range of signed differences between control instances.

| Node configuration | Warmups | Pairs per process | Comparison processes | Median change | Control processes | Control range |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Default | 2 | 201 | 12 | +0.10% | 6 | −5.25% to +4.17% |
| Default | 80 | 161 | 8 | −0.44% | 8 | −3.46% to +5.93% |
| `--no-liftoff --wasm-num-compilation-tasks=1` | 100 | 301 | 12 | −0.35% | 6 | −4.16% to +2.52% |

Finally, repeating the original harness with `--samples 201 --filter '^GeoJSON lines, 8 layers$'` in six fresh processes, alternating module order, gave approximately +0.5%, −1.4%, −0.7%, −1.7%, −0.7% and +0.1% after correcting for order. The median was −0.7%. After each comparison, running the same command with the left module file in both positions gave +1.0%, +3.7%, +1.1%, +4.6%, +1.2% and +0.7% for the right instance. All twelve runs reported identical RGBA on the checked frame. The harness checks the first image of a single view.

The earlier +1.5% did not repeat. Identical binaries can differ by more than the one-percent budget in this setup. Keep the smaller index for now. The measurements neither isolate a code placement effect nor exclude a smaller regression. Use same-binary controls and both orders before attributing a small difference to an editor change.
