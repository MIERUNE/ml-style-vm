# Structural revisions through a retained StyleCompiler

Measured on 2026-12-22 at `93979e8` on macOS arm64, Rust 1.100.1, release
mode, for [ADR 0004](../../adr/0004-structural-layer-edits.md).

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
