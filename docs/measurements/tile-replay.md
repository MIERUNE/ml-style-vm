# Replaying tile scans

The Tile replay workflow compares a PR with its base. A weekly run and manual
dispatch compare with `7c11b71`, a fixed main revision with the matching scan
API. Both builds use the head workload and toolchain and their own lockfiles.
Each run saves the raw samples and counts for 90 days. Keep the baseline fixed
across small PRs. When the scan API changes, record the old and new results on
an overlapping revision before advancing the baseline.

## Local runs

Use Rust 1.100 with the wasm32-unknown-unknown target and Node 26. Supply a
second checkout for BASE or use the current checkout for a control run.

```sh
cargo test --locked --features internal-filter-profile --test tile_replay
cargo bench --locked --bench tiles --features internal-filter-profile > counts.ndjson
node --no-liftoff --no-wasm-lazy-compilation scripts/bench-tiles.ts "$BASE" tiles.json
```

The fixture has 512 features, ten layers, and two paint outputs. Roads repeat
eight input tuples. The names workload gives each row a distinct string.
Dictionary B reverses the meaning of value indices. The scalar oracle checks
every ordered filter list, including invisible layers, and compares typed paint
values through A → A → B → A and a zoom round trip. It also varies the filter
zoom independently of the display zoom.

## Reading the results

- `counts.ndjson` is a separate native build, one replay per workload. The
  matcher counts plan construction, input and classified rows, owned feature
  conversions, grouped row hits, cross-scan hits and misses. Constraint analyses
  count expressions examined, so one new interval can trigger many analyses.
  Property binds and bytecode binds include the first dictionary. Property hits
  count whole rows. Per-expression memoization is separate.
- Each timed phase averages 64 independent workers. Plan creation starts from
  compiled layers. Scan creation prepares paint evaluation. Filter timings
  include visibility selection, binding and result disposal. Paint evaluates
  both outputs for all inputs. Each set of workers survives the cold, repeated,
  dictionary switch, return and zoom phases. Input generation and correctness
  checks are outside timing.
- Native, Wasm without SIMD and Wasm with SIMD each report 26 metrics. The
  runner alternates order for 20 pairs and repeats the comparison on one head
  binary as a noise control. The Node flags compile Wasm eagerly with the
  optimizing compiler so warmup of one side cannot give it a tiering advantage.
  Enabling those flags changes what is measured relative to browser startup.
- Compare only runs using the same workload hash, baseline, target and build
  settings. Check individual pairs and the A/A control before interpreting an
  apparent change. The existing 5% and Holm-adjusted sign test are informational
  here. Only correctness and explicit work invariants fail the replay. Existing
  auto-merge thresholds remain separate.

On macOS arm64 with Rust 1.100.1 the first roads filter pass built eight
features, with 504 local hits. The repeat built zero and served those eight
representatives from the cross-scan cache. Paint reused all 512 rows on the
repeat. The distinct input built 512 features on the first filter pass and
448 on the repeat. These observations describe this workload only.
