---
type: Measurement
title: Call-scoped spatial evaluation in ml2drender
status: draft
---

# Call-scoped spatial evaluation

Compared the coordinate-owning VM at `8fbdc9e` and ml2drender at `50ffba5` with this branch and its companion renderer changes. Both builds used a sibling path dependency. The size comparison uses the browser artifact on macOS arm64, Rust 1.100.1, the default renderer features and no benchmark exports.

| Variant | Raw bytes | gzip bytes | gzip change from baseline |
| --- | ---: | ---: | ---: |
| Feature coordinates | 4,945,388 | 1,752,941 | 0 |
| Provider stored in EvalContext (rejected) | 4,953,765 | 1,753,593 | +652 |
| Provider passed per call | 4,955,523 | 1,755,566 | +2,625 |
| Per call with shared tree evaluation | 4,954,100 | 1,755,533 | +2,592 |

Embedding a worker-local evaluator in `EvalContext` broke the existing thread-safety contract. Passing the provider only during evaluation preserved that contract and let the host use local mutable state. Compared with the rejected variant, the initial per-call build grew by 1,629 bytes in the code section, 128 bytes in data and one byte elsewhere. The link map showed separate entry points for binding globals around ordinary and spatial evaluation. Sharing the tree entry point saved 1,423 raw bytes and 33 compressed bytes. Compression depends on the whole module, so per-function raw sizes cannot account exactly for the gzip delta.

## Reproduction

Use sibling VM and renderer checkouts. In the renderer, point the `ml2drender-style` dependency in `crates/core/Cargo.toml` at the VM checkout, refresh the lockfile and run the following from the renderer root for each revision pair. Use the same target directory and toolchain. The intermediate builds were local experiments.

```sh
cargo rustc --locked --target wasm32-unknown-unknown --profile wasm -p ml2drender-wasm -- -C link-arg=--Map="$PWD/link.map"
file=target/wasm32-unknown-unknown/wasm/ml2drender_wasm.wasm
wc -c < "$file"
gzip -9cn "$file" | wc -c
```

To verify the input contract run `cargo test --locked --features archive,internal-testing --test spatial_host --test thread_safety --test evaluation --test expression` in the VM checkout. The host tests include missing input, skipped errors, archive restoration, global state, repeated original indices and spatial paint after attribute filter reuse. The renderer tests exercise borrowed paths and queries against an index after the renderer is dropped.

## Scan input checks and non-spatial controls

The new baseline includes #189 and #194. Compare VM `34415c4` with ml2drender `50ffba5` against the API in VM `3b99ce9` with ml2drender `5e7e1da`. Use the sibling path setup above. The browser artifact grew from 4,946,885 to 4,957,580 bytes, or 1,752,896 to 1,756,059 bytes with gzip (+3,163 bytes against a 4,096-byte limit). Omit all probe code from both size builds.

For timings use Rust 1.100.1, the renderer’s `wasm` profile and `wasm32-wasip1` SIMD on macOS arm64 with Node 26.13.0 and `--no-liftoff`. Start a fresh process for each sample. Alternate A then B and B then A for twelve pairs. Repeat with the identical baseline binary for A and B to estimate run-to-run variation. The timed candidate used the same runtime code as the size comparison except for the wording of a missing-state error. The renderer test for state changes is excluded from release builds.

Use the public Americana and Liberty styles with locally cached assets. Start each round with a new renderer. After construction, visit four 512 px z14 tiles starting at (14549, 6451) in Tokyo or (8802, 5374) in Berlin with offsets (0, 0), (1, 0), (1, 1), (0, 1). Sum `set_view`, `needs`, `provide` and `render` time excluding asset reads and divide by four. Discard two warmups and take the median of five rounds. Fixtures and probe builds were local. The [paired samples](spatial-pairs.csv) allow recomputing the summary without fetching changing public assets.

For the synthetic z0 test, encode 10,000 points in one MVT layer at extent 4096. For index i use k = 3947i mod 10000, x = 68 + 40(k mod 100), y = 68 + 40 floor(k / 100). Give every second, tenth and hundredth point a respective marker. Use a red circle of radius 1.5. The attribute filter selects the first marker. Test containment in the rectangle from (−126, −75) to (126, 75), distance below 8,500,000 m from (0, 0), and containment after checking the tenth or hundredth marker. Time bucket construction separately from the first frame including renderer construction and tile input. Average three bucket calls per round. Discard two warmups and take the median of eleven rounds. All 26 RGBA outputs, six selections and 20 query results matched.

Times are milliseconds. The two medians summarize each build independently. The paired change is the median of 100 × (B / A − 1) computed within each pair. The last column is the median absolute paired change for the identical-binary control. It describes variability and does not establish equivalence.

| Case | A | B | Ratio of medians | Paired change | B slower | A/A variability |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Americana Tokyo | 6.354 | 6.433 | +1.3% | +0.9% | 8/12 | 2.7% |
| Americana Berlin | 4.061 | 4.140 | +1.9% | +1.0% | 7/12 | 2.9% |
| Liberty Tokyo | 8.625 | 8.799 | +2.0% | +0.7% | 7/12 | 3.2% |
| Liberty Berlin | 4.361 | 4.309 | −1.2% | −0.1% | 6/12 | 2.5% |
| Attribute bucket | 0.085 | 0.088 | +3.6% | +3.5% | 12/12 | 1.2% |
| Attribute frame | 1.626 | 1.667 | +2.5% | +2.1% | 9/12 | 2.7% |
| Within | 2.350 | 2.043 | −13.1% | −11.8% | 0/12 | 2.5% |
| Distance | 2.770 | 2.507 | −9.5% | −8.2% | 0/12 | 1.8% |
| Reject 90% | 1.369 | 0.992 | −27.6% | −27.3% | 0/12 | 2.4% |
| Reject 99% | 1.215 | 0.827 | −32.0% | −32.9% | 0/12 | 3.6% |

The initial six-process run showed 1.8–2.7% higher frame times in all four public cases. Repeating the same earlier binaries for ten pairs gave ratios of medians from −2.1% to +2.8%. With the API changes above, the four paired medians are between −0.1% and +1.0%. The absolute variation of the identical-binary control is larger in every case. This experiment cannot establish a frame regression or rule out a small one. It measures Node WASI on one machine.

The synthetic attribute-only bucket was slower in every pair. To isolate the cost of preparing host inputs for non-spatial filters, a diagnostic Wasm module selected between two paths at runtime. At bucket entry, check that neither the filter nor sort property reads coordinates and that no later reader needs stored geometry. On eligible buckets, the alternate path evaluates both expressions directly and skips construction of the host shape and spatial row. Keep all other paths unchanged. Run the same module ten times per path in alternating order with the same fixtures and warmups. The CSV labels these pairs `dispatch`, with ordinary evaluation in column B.

The alternate path reduced the attribute bucket median from 89 to 81 µs and won all ten pairs. The paired change was −9.1% for that bucket and +1.1% for the synthetic frame. The four public paired changes in table order were +1.1%, −1.0%, −2.8% and −0.4%. Preparing spatial input for every row costs time in isolation. The experiment does not isolate any one instruction or explain a consistent end-to-end slowdown. The extra path remains experimental.

## Recheck after source option comparisons

After #196, the same browser build procedure with VM `e044ebd` and renderer `50ffba5` produced 4,946,757 bytes, or 1,752,583 with gzip. VM `1f15808` and the renderer sources from `5e7e1da` produced 4,957,588 bytes, or 1,756,103 with gzip. The increase was 3,520 bytes. This recheck includes the additional state guard on direct filter plans and the encapsulated row methods. The timing table above predates these changes.
