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
