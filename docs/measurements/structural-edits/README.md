---
type: Measurement
title: "Structural revisions through a retained StyleCompiler"
status: stable
---

# Structural revisions through a retained StyleCompiler

Measured on 2026-12-22 at `93979e8` on macOS arm64, Rust 1.100.1, release mode, for [ADR 0003](../../decisions/0003-incremental-updates.md#atomic-layer-edits).

[structural_probe.rs](structural_probe.rs) reports the median of 60 runs in
thread CPU microseconds after 10 warm-ups. The machine's load average was
48–92 during the runs. Thread CPU excludes preemption but not cache
contention. Americana's retained compile measured 3.3 ms in the quieter
[layer edit run](../layer-edits/README.md). Compare rows within this table,
not with other runs.

| Operation | Liberty | Americana |
| --- | ---: | ---: |
| Fresh `StyleCompiler` | 809 | 25,370 |
| Retained, same document | 223 | 5,542–6,083 |
| Retained, add or remove one overlay layer and source | 232 | 5,289–5,331 |
| Retained, move one layer | 246 | 5,154–5,284 |
| `serde_json` equality of every layer | 49 | 2,224–2,555 |
| `LayerEditor`, one paint edit on the overlay layer | 7 | 7 |

Americana ranges cover two runs. The overlay is a GeoJSON source with an
empty feature collection and one circle layer on top. The move takes the
sixth layer to the sixth position from the top.

A `sample` profile of Americana alternating between the base document and
the overlay document, 6,203 samples in 8 seconds, attributed by top of stack:

| Work | Share |
| --- | ---: |
| JSON equality (`Syntax::eq`, `memcmp`, `indexmap` lookup and its SipHash) | 66% |
| JSON hashing for program keys (`hash_json`, foldhash) | 10% |
| Nesting checks (`check_depth`) | 8% |
| Validation, grouping and the rest | 16% |

The SipHash frames come from `serde_json`'s `preserve_order` map, not from
this crate's hashers.

## Move prototype, 2026-12-23

On the same pinned 384-layer Americana input, the prototype on fc0a758
alternates the move between indices 5 and 378. Before timing, the probe
checks layer IDs and both group indices against a fresh editor in each
direction. Each value below is median thread CPU in microseconds for
60 operations after 10 warmups, in a separate invocation of the probe.

| Operation | Run 1 | Run 2 | Run 3 |
| --- | ---: | ---: | ---: |
| Retained `StyleCompiler` | 3,311 | 3,460 | 3,348 |
| `LayerEditor::move_layer` | 4.79 | 4.71 | 4.79 |

Compare rows within this run. These timings cover the VM only.
The [session probe](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/session.md) covers the transfer to the renderer.
On macOS arm64 with Rust 1.100.1 we used a separate release binary with
LTO and the default VM features. From the patched VM checkout, with
`ASSETS` pointing to the styles checked below, run

```sh
bench=$(mktemp -d)
cat > "$bench/Cargo.toml" <<EOF
[package]
name = "reactive-move-probe"
version = "0.1.0"
edition = "2024"
[[bin]]
name = "reactive-move-probe"
path = "$PWD/docs/measurements/structural-edits/structural_probe.rs"
[dependencies]
ml-style-vm = { path = "$PWD" }
serde_json = "=1.0.157"
[profile.release]
lto = true
EOF
cargo build --manifest-path "$bench/Cargo.toml" --release --target-dir "$bench/target"
for pass in 1 2 3; do
  "$bench/target/release/reactive-move-probe" "$ASSETS/americana.json"
done
```

## State default prototype, 2026-12-23

The same probe appends one circle layer and source to Americana's 384
layers and binds `circle-radius` to `["global-state", "overlay-size"]`.
It alternates the declared default between 6 and 7, keeping declarations,
resources and overrides otherwise fixed. Before timing, it checks the
resulting radius in both directions. Exactly one layer was refreshed.

| Median thread CPU in µs | Run 1 | Run 2 | Run 3 |
| --- | ---: | ---: | ---: |
| Retained `StyleCompiler` | 3,383.62 | 2,947.33 | 2,882.04 |
| `LayerEditor::set_state_default` | 2.62 | 6.25 | 2.62 |

Use the release binary and three invocations in the move section above.
Each invocation performs 10 warmups and 60 measured updates per method.
The VM time depends on how many layers read the key and the complexity of
their declarations. The [session probe](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/session.md) covers the binding.

## Overlay membership, 2026-12-23

Using the [move probe setup](#move-prototype-2026-12-23) and the pinned
384-layer Americana input, alternate between the original document and
one extra circle layer with a dedicated inline GeoJSON source. The
editor receives only source metadata. Building a GeoJSON index and drawing
are renderer costs. The probe first compares IDs and both layout group
indices with a fresh editor in each direction. Each cell is median thread
CPU in microseconds over 60 operations after 10 warmups.

| Operation | Run 1 | Run 2 | Run 3 |
| --- | ---: | ---: | ---: |
| Retained `StyleCompiler` | 2,374 | 2,603 | 2,784 |
| `LayerEditor` with source metadata | 19.96 | 19.62 | 19.12 |

The three medians meet the 50 µs target for this workload. The [session
probe](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/measurements/structural-edits/session.md#overlay-membership-2026-12-23) measures serialized
payloads separately. The renderer also measures submission through render
and tests mesh retention on 384 independently filtered layers.

## Reproduction

Set `ASSETS` to the absolute path of the directory with
[`liberty.json` and `americana.json`](../layer-edits/styles.sha256).
Run from the repository root. The probe comes from this checkout and
the library from the measured revision. To measure the latest committed
code, replace `93979e8` with `HEAD`.

```sh
set -eu
checksums="$PWD/docs/measurements/layer-edits/styles.sha256"
(cd "$ASSETS" && shasum -a 256 -c "$checksums")
work=$(mktemp -d)
git archive 93979e8 | tar -xf - -C "$work"
cp docs/measurements/structural-edits/structural_probe.rs "$work/examples/"
for style in liberty americana; do
  (cd "$work" && cargo run --locked --release --target-dir target \
    --example structural_probe -- "$ASSETS/$style.json")
done
```

For the profile, build with `CARGO_PROFILE_RELEASE_DEBUG=true`, loop the
alternating compile for 12 seconds and run `sample <pid> 8 1`.
