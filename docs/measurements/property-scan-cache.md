---
type: Measurement
title: "Property scan caching, 2026-12-17"
status: stable
---

# Property scan caching, 2026-12-17

The row cache helped when a scan saw repeated inputs. Starting a new scan for each small group could cost more than the cache saved. See also the later [paint scan reuse experiment](https://github.com/MIERUNE/ml-style-vm/blob/833b0280710a728a5d7ed1e4e47be3052ca1dd3f/docs/render/integration/composite-endpoints.md#reusing-a-paint-scan-across-buckets).

## Property scan trade-offs

On an Americana z14 tile with 7,063 features, the native six-property
benchmark took 138.5 ns per row at 203d2a9 and 45.4 ns with row caching.
The Tokyo rendering comparison over 235 views showed no clear change in
total rendering time.

The largest observed short-scan regression was **45.1%** for a fresh scan
per 16 features, from 136.3 to 197.8 ns per feature
(`(197.8 / 136.3 - 1) × 100`). This measures property evaluation including
scan creation and destruction. It does not measure frame time.

The standard `line_paint` benchmark splits 16 features across ten layers.
A separate local probe used only the first layer of [that benchmark](../../benches/line_paint.rs),
its six paint keys and zoom 14.5. It built the plan and tagged features
before timing, skipped filtering and passed each result slice to `black_box`.
For the 16-feature case, each scan evaluated the same table with numeric
`brunnel = 0` and `ramp` ranging from 0 through 15 in order. The dictionary
switch cases used 1,024 features grouped into distinct tables of the stated size.

Both native builds used macOS arm64 and Rust 1.100.1 with the Cargo bench
profile. Each round evaluated 65,536 features. The table gives the median
of four run medians in ns per feature, with nine rounds per run and
alternating build order.

| Workload | 203d2a9 | c770887 |
| --- | ---: | ---: |
| Fresh scan per 8 features | 159.3 | 220.0 |
| Fresh scan per 16 features | 136.3 | 197.8 |
| Reused scan, new dictionary every 8 features | 109.7 | 135.6 |
| Reused scan, new dictionary every 32 features | 98.5 | 116.2 |

Short scans can pay for inserting rows without getting a hit. A single early
hit also keeps lookups enabled for the rest of that dictionary, even if
all subsequent keys are unique.

## Render regression check

With ml2drender `1df56b8` held fixed, ml-style-vm `203d2a9` and `c770887`
matched on **1,851 case statuses** and **1,107 RGBA hashes**. The 744
skipped cases had no images. The same nine cases exceeded the reference
pixel tolerance in both builds and their rendered images had matching hashes.

| Suite | Pass | Fail | Skip | Statuses compared | Hashes compared |
| --- | ---: | ---: | ---: | ---: | ---: |
| MapLibre GL JS | 1,087 | 9 | 744 | 1,840 | 1,096 |
| ml2drender projected views | 11 | 0 | 0 | 11 | 11 |
| Total | 1,098 | 9 | 744 | 1,851 | 1,107 |

Run the native CLI once per VM revision in separate ml2drender checkouts
with separate build directories. Set the workspace dependency
`ml2drender-style` to the corresponding VM path. Use the same toolchain
(Rust 1.100.1 on macOS arm64) and fixtures in both runs. The recorded
`fixtures/VERSION` lists MapLibre GL JS `99db4c8b80c0c2edd160fb753468cc6c2d7987a8`
and demotiles `601ae60796ceceda2cbd2ed3d2ea92d17a84be4b`.

```sh
cargo run --release --locked --bin ml2drender -- render-tests
```

Compare `target/test-report/render/results.json` from each checkout by
unique case ID. The CLI computes `hash` with fixed-key SipHash over RGBA
bytes. The following check includes skipped statuses and detects missing
or additional cases. Run it from the parent of the two checkouts.

```python
import json
from pathlib import Path

def results(checkout):
    rows = json.loads((Path(checkout) / "target/test-report/render/results.json").read_text())
    cases = {r["id"]: (r["status"], r.get("hash")) for r in rows}
    assert len(cases) == len(rows)
    return cases

before, after = results("before"), results("after")
assert before == after
print(len(after), sum(bool(h) for _, h in after.values()))
```
