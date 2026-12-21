# Property names and RGBA array conversion in expression replay

On 2026-12-22 we reviewed the 4,586 reduced reports from the
[210,000-request comparison](../expression-differential.md). Three
[documented compatibility differences](../../compatibility.md#property-names-and-match-labels)
accounted for 4,325 reports. Each request contributes only its first
difference. Many requests exercise the same behavior.

| Generator | Seed | Match label | Inherited property | RGBA array | Remaining |
|---|---:|---:|---:|---:|---:|
| typed | 3 | 1,160 | 235 | 0 | 83 |
| typed | 4 | 1,153 | 199 | 0 | 95 |
| typed | 5 | 1,142 | 202 | 0 | 83 |
| basic | 2 | 7 | 68 | 1 | 0 |
| basic | 3 | 10 | 62 | 1 | 0 |
| basic | 4 | 9 | 74 | 2 | 0 |
| **Total** | | **3,481** | **840** | **4** | **261** |

## Evidence

- **Match labels.** Rust compiled the input. The JS duplicate-label error
  pointed to a unique `__proto__`, `constructor`, `toString` or
  `hasOwnProperty` label. The [JS label table](https://github.com/maplibre/maplibre-style-spec/blob/825d7121b0540ab97ce2161d3b459b8a6c1bf7fb/src/expression/definitions/match.ts#L85-L89)
  can already resolve those names before any label is inserted.
- **Inherited properties.** For the failing case, replace only a missing
  `__proto__` key in a feature `get` or `has` with a different missing key.
  Leave literal payloads and supplied keys intact. The [JS lookup](https://github.com/maplibre/maplibre-style-spec/blob/825d7121b0540ab97ce2161d3b459b8a6c1bf7fb/src/expression/compound_expression.ts#L219-L226)
  can reach the object prototype.
- **RGBA arrays.** For a translucent `to-color(to-rgba(c))`, remove the
  inner conversion after checking that the input alpha is strictly between
  0 and 1. JS [passes the normalized RGB channels](https://github.com/maplibre/maplibre-style-spec/blob/825d7121b0540ab97ce2161d3b459b8a6c1bf7fb/src/expression/definitions/coercion.ts#L82-L87)
  to a [constructor that assumes premultiplication](https://github.com/maplibre/maplibre-style-spec/blob/825d7121b0540ab97ce2161d3b459b8a6c1bf7fb/src/expression/types/color.ts#L64).

For the last two groups, the modified request had to preserve the tagged
Rust result and make the engines agree under the original comparator.
Six requests still differed after changing the missing lookup key. The
presence of a name in the expression alone cannot identify the cause.

## Remaining reports

All 261 were value differences in typed inputs. There were 170 colors,
39 arrays, 33 strings and 19 numbers. Of the colors, 168 agreed after
rounding premultiplied RGBA to 8 bits. For seed 4 request 15834 and seed 5
request 3419, replacing the absent key also brought the rounded colors
into agreement, but smaller numeric differences remained. Both reports
stay in this group.

The numeric differences can be large. In seed 5 request 7598, the two
values of `tan(2.5)` differ by one ULP. Multiplying by 1e21 before applying
`sin` gives about 0.6581 in Rust and −0.7246 in JS. To check each stage,
replay the nested `tan` and multiplication expressions separately with
the same feature state.

```json
{"expression":["sin",["*",1e21,["tan",["feature-state","fs"]]]],"cases":[{"featureState":{"fs":2.5}}]}
```

### Precision recheck

[`precision.py`](precision.py) rechecks the 897 typed value and runtime
reports with a looser comparator. Numbers agree within 4 ULPs (64 for color
channels) or 1e-12 absolute, and strings agree when they differ only in such
numbers. Reports with a prototype-name lookup count separately unless they
already agree. Regenerated at `d1d169a` for seeds 3–5:

| Group | Reports |
|---|---:|
| Prototype-name lookup, still different | 637 |
| Agree under the looser comparator | 243 |
| Agree, and contain `tan` | 16 |
| Differ and contain `tan` (seed 5 request 7598 above) | 1 |

This covers all 261 remaining reports. The near-zero cases are mostly color
channels that cancel after an HCL round trip, such as a green channel of
7.468544266833e-7 in JS and 7.468544266875e-7 in Rust. The `libm` crate's
`tan` differs from V8 by one ULP at some inputs. V8 is correctly rounded at 1
and 1.5. For example, `tan(1)` is 1.5574077246549023 in V8 and
1.557407724654902 in Rust; the exact value is 1.55740772465490223….

## Reproduce

Generate the six JSONL reports with the release build and package pin in
the [original measurement](../expression-differential.md#reproduce).
The generator used for this run was at `9083de4`. To cross-check the
classification, build `expression_replay` in a separate checkout of
[the classifier at 7c952de](https://github.com/MIERUNE/ml-style-vm/blob/7c952de8da57d96c826802fd51f2061bca91d84e/examples/expression_replay/known.rs).
Set `classifier` to the absolute path of that release binary. Run the
commands below from the checkout containing the tests and reports. The
per-seed counts appear on stderr. Exit 1 is expected for each comparison
that finds differences.

```sh
for file in typed-3.jsonl typed-4.jsonl typed-5.jsonl basic-2.jsonl basic-3.jsonl basic-4.jsonl
do
    "$classifier" --compare < "$file" > "$file.classified"
done
cargo test --locked --test compatibility expressions
python3 docs/measurements/expression-replay/precision.py typed-3.jsonl typed-4.jsonl typed-5.jsonl
```

The Rust tests run without Node. The [saved controls](edge-cases.jsonl)
can also be passed directly to the original example with `--compare`.
