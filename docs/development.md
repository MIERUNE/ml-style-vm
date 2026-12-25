# Development

Run `cargo test --locked` from the repository root for the default suite.
The checked-in fixtures work offline. Choose additional checks by the
behavior you want to verify.

| Task | Where to start |
| --- | --- |
| Compare Rust execution paths | [Property tests](#property-tests) and [evaluation invariants](#checking-evaluation-invariants) |
| Compare with Style Spec JS | [Generated expressions, filters and GL JS integration styles](#upstream-comparisons) |
| Reproduce a fuzzer failure | [Fuzzing](#fuzzing) |
| Update an upstream fixture | [Compatibility cases](#compatibility-cases) and [Style Spec updates](#updating-the-style-spec) |
| Inspect CI results | [Code coverage](#code-coverage) and [benchmark comparisons](benchmarks.md#pull-request-comparisons) |
| Update a guide or design record | [Documentation checks](#documentation-checks) and [architecture decisions](#architecture-decisions) |
| Prepare a release | [Public API compatibility](#public-api-compatibility) and [releasing](releasing.md) |

## Local checks

Run [the check script](../scripts/check.sh) from the VM checkout. Use Node 26, Python 3 and the Rust toolchain in CI. For a full run, install PyYAML and set up Rust once with `rustup toolchain install 1.100 --profile minimal --component rustfmt,clippy --target wasm32-unknown-unknown,thumbv7em-none-eabihf`. Set `RUSTUP_TOOLCHAIN=1.100` in the shell so local checks use those targets.

| Command | Coverage |
| --- | --- |
| `./scripts/check.sh quick` | Workspace formatting, local documentation links, benchmark and automation tests in Node, default library tests |
| `./scripts/check.sh full` | Formatting, CLI, Clippy including VM collection rules and Wasm, rustdoc, documentation and OKF, Node checks, default and all-feature tests, embedded builds and tests without default features |
| `./scripts/check.sh kani` | Library proofs with archive support after installing Kani 0.69.0 and running `cargo kani setup` |
| `./scripts/check.sh downstream ../ml2drender` | Test the renderer core against the local VM, including uncommitted source changes |

The full run fetches the pinned OKF validator. CI also runs platform-specific jobs such as Linux libFuzzer smoke tests, packaging and the feature matrix. To repeat an individual step use `docs`, `bench`, `lint`, `rustdoc`, `no-std` or `test` with an optional quoted feature list, for example `./scripts/check.sh test "internal-testing archive"`.

For downstream checks, use a trusted ml2drender checkout with its fixtures. The [runner](../scripts/check-downstream.py) copies only the root manifest and lockfile into a temporary workspace and links the live crates and fixtures. It checks that Cargo selected the local VM before running the core library tests with the temporary lockfile frozen. Build artifacts persist under the VM's `target/downstream` by default. Set `CARGO_TARGET_DIR` to choose a different cache.

## Documentation checks

Run `cargo test --locked --doc --all-features` to check the Rust examples
in the README, [usage guide](usage.md), [style tools](style-tools.md) and
library documentation.

Run `node --test scripts/docs.test.mjs` from the repository root after staging
new files. CI checks relative inline links and heading fragments in the README,
changelog and Markdown under `docs/` against the files tracked by Git.
It skips external URLs and examples in code spans and fenced blocks.

Every guide needs a path from the repository README. Link each issue note and measurement directly from its [issue index](issues/README.md) or [measurement index](measurements/README.md), including nested guides.

Knowledge records under `docs/decisions/`, `docs/issues/` and `docs/measurements/` follow [Open Knowledge Format (OKF)](https://github.com/open-knowledge-format/open-knowledge-format) v0.3, with [docs/index.md](index.md) as the bundle root (`okf_version: "0.3"`). Every record requires YAML frontmatter with `type` (`ADR`, `Issue` or `Measurement`), `title` matching the `#` heading, and `status` (`draft` for proposals or open issues, `stable` for accepted decisions or recorded measurements, `deprecated` with `superseded_by` when superseded). Optional OKF fields (`tags`, `sources`, `generated`, `verified`, `stale_after`) may be added when creating or updating records without fabricating historical timestamps. Guides and index files without a `type` field remain plain Markdown (`W120` non-concept files). Run `python3 scripts/check-okf.py` to check OKF conformance against the pinned upstream validator; when upstream releases a new OKF version, update the pinned revision in `scripts/check-okf.py` and the frontmatter checks in `scripts/docs.test.mjs`.

## Architecture decisions

Give each new decision the next four-digit number and a short topic name such as `0002-bytecode-vm.md`. Keep the number stable so references remain valid. Use the same numbered title in the frontmatter and the first heading.

Find architecture decisions in the [record index](index.md#architecture-decisions). The `status` of each record is `stable` once accepted and `draft` while proposed. Track remaining questions in the [issue index](issues/README.md) and link to [measurements](measurements/README.md) for the revision, workload, results and reproduction steps.

## Evaluating changes to batch APIs

Before extending the batch APIs, try the existing plans and scans on a real
workload. Check that the results match the application's current implementation
and measure the full cost of processing a batch, including input conversion,
memory allocation and output handling.

## Public API compatibility

Tag stable releases as `vX.Y.Z`. CI compares the default public API with the highest stable version tag reachable from the pull request’s base commit or the pushed commit on main. Until the first tag, the job records a skip in the Actions summary.

See [API compatibility measurements](measurements/api-0.2.md#reproduction) for the comparison commands and results.

## Compatibility cases

See [reference versions](compatibility.md#reference-versions) for the sources
of each rule. In the commands below, `PKG` is the installed package directory
for the [pinned Style Spec](../reference/style-spec.json), including
`dist/index.mjs`. The [filter syntax fixture](#filter-syntax) uses a separate
package version.

Keep the upstream `v8.json` unchanged. Use [compatibility.json](../reference/compatibility.json)
for behavior missing from its machine-readable fields. Record the upstream version and source for
each rule. The [schema](../reference/compatibility.schema.json) describes the file for editors.
The generator checks layer and property names, types, enum values and conflicting fallbacks against v8.

- A direct `ref` inherits both groups of fields from its parent. Missing parent fields leave child
  declarations intact. Explicit nulls override them. The compiler compares raw layout fields for
  `layout_group_index` and adds the zoom fields for `layout_zoom_group_index`.
- `refProperties.allowedOnRef` lists inherited fields that validation also accepts on the child. For example, a child may declare `minzoom`, but the parent's `minzoom` takes precedence when present.
- A paint fallback with `when: "absent"` applies only to an omitted property. The renderer treats
  an explicit null outline as declared. For symbol overlap, `when: "unset"` includes null, and
  `booleanValues` lists the legacy results for false and true.

Run `node scripts/gen-compatibility.ts > src/style/compatibility.rs` after changes. Keep independent
examples in `tests/compatibility.rs` or the optimizer fixture. Deriving expected results from the
same declaration would hide mistakes in the rules.

Record optimizer behavior that the upstream reference tables cannot express in [`tests/compatibility/optimizer.json`](../tests/compatibility/optimizer.json). Give each case a stable name, the reason it matters, an input style, and the expected output. Include a source or reproducible observation in the reason when it depends on another implementation. `cargo test --test compatibility` checks the output, repeated optimization and layer sharing. The same fixture can cover later rewrites that rely on the recorded behavior. Use `expected_sharing` for cases that depend on a particular MapLibre layout grouping. List layer IDs in each group in document order, and list groups by their first layer.

### CSS color keywords

The [named color fixture](../tests/compatibility/named-colors.json) records RGBA bytes
from the [pinned Style Spec](../reference/style-spec.json) for all 148 CSS color names and `transparent`.
The generator reads the names from the installed package and calls its
`parseCssColor` for each expected value. Normal test runs use the checked-in fixture.

```sh
node scripts/named-colors.mjs "$PKG" > tests/compatibility/named-colors.json
cargo test --locked --test css_color
```

### Upstream color spaces, migration, and layout-grouping fixtures

Three additional fixtures record outputs from the pinned Style Spec package.

- [color-spaces.json](../tests/compatibility/color-spaces.json) — `Color.parse` (`rgba`, `premultiplied`, `displayP3`, and rejected CSS Color 4 forms) and `Color.interpolate` across `rgb`, `lab`, `hcl`, `oklab`, and `oklch`.
- [migrate.json](../tests/compatibility/migrate.json) — `featureFilter` and `normalizePropertyExpression` outputs across legacy filters and stop functions, verifying both evaluation parity and that migrated filters remain VM-compiled.
- [layout-groups.json](../tests/compatibility/layout-groups.json) — `groupByLayout(derefLayers(...))` sharing groups for `ref`, zoom bounds, filters, and layout key order.

```sh
node scripts/color-spaces.mjs "$PKG" > tests/compatibility/color-spaces.json
node scripts/migrate-oracle.mjs "$PKG" > tests/compatibility/migrate.json
node scripts/layout-groups.mjs "$PKG" > tests/compatibility/layout-groups.json
cargo test --locked --test css_color --test migrate --test compatibility
```

### Filter syntax

The [filter syntax fixture](../tests/compatibility/filter-syntax.json) records `isExpressionFilter` decisions from
`@maplibre/maplibre-gl-style-spec` 26.4.4. It combines ambiguous and invalid
filters with layer filters from MapLibre GL JS render tests at
`99db4c8b80c0c2edd160fb753468cc6c2d7987a8`. Set `SYNTAX_PKG` to the
26.4.4 package and `RENDER_TESTS` to the render test directory at that revision.

```sh
node scripts/filter-syntax.ts "$SYNTAX_PKG" "$RENDER_TESTS" > tests/compatibility/filter-syntax.json
cargo test --lib syntax_matches_upstream_is_expression_filter
```

### Filter results

The [filter results](../tests/compatibility/filter-results.json) record JavaScript
`featureFilter` outputs from the pinned package. Each string represents one zoom,
with one bit per property object in input order. The Rust test compares both scalar
and planned evaluation with these results and checks 2,000-element membership
lists separately.

```sh
node scripts/filter-results.ts "$PKG" > tests/compatibility/filter-results.json
cargo test --locked --test filter_results
```

## Code coverage

CI measures native unit and integration tests with all features enabled. Each run keeps the LCOV report as the `coverage` artifact for seven days and uploads it to [Codecov](https://app.codecov.io/gh/MIERUNE/ml-style-vm). Doctests, WebAssembly and separate feature configurations run outside this report.

To inspect uncovered lines locally, install [cargo-llvm-cov](https://github.com/taiki-e/cargo-llvm-cov) and run the following commands.

```sh
rustup component add llvm-tools-preview
cargo llvm-cov --locked --all-features --lib --tests --html
```

Open `target/llvm-cov/html/index.html` in a browser.

### Comparing line coverage

Run `cargo llvm-cov --locked --all-features --lib --tests --lcov --output-path target/lcov.info`
in each checkout. Count `DA` records with a nonzero hit count, grouped by source path
and line number. Randomized tests may change a few lines between runs.

```sh
awk -F, '/^DA:/ { lines++; hit += ($2 > 0) } END { print hit, lines, 100 * hit / lines }' target/lcov.info
```

## Tests and generated data

Run `cargo test --locked` for unit tests, documentation examples and 645 expression fixtures. Use `cargo test --locked --features internal-verify-vm` to cross-check successful compiled expression results against the tree evaluator.

Run `cargo package --locked` followed by `node scripts/test-package.ts` to check the benches and examples in the unpacked crate and test it from a separate Cargo project. The consumer enables `serde_json/arbitrary_precision` so the tests can exercise JSON numbers outside the range of `f64`.

Run `node scripts/test-wasm.ts` with Node 26 and the Rust `wasm32-unknown-unknown` target installed. CI runs this command on Ubuntu. It uses the same fixture loop, expected results, six-significant-digit comparison and known failure list as the native test.

### Bytecode verification and testing features

Debug builds, unit tests and `internal-verify-vm` check each compiled bytecode function before use, including the single-input probes that build numeric filter ranges. Archive restoration runs the same checks in all builds. Every jump must point to an earlier instruction, every operand must fit its frame or table, and every path to a temporary read must first write that temporary. The verifier also checks cached input slots and the ordering of binary search tables. It walks the tape once using two bytes of scratch space per instruction. It adds no checks to the evaluation loop. Archives still require a trusted source.

Run `cargo test --lib --features archive -- compiler::bytecode expr::tests::restored_match` to exercise malformed programs.

The `internal-testing` feature exposes evaluator controls, inspection methods and counters for tests and comparative benchmarks. The hidden `ml_style_vm::internal_testing` module also exposes counters with `internal-verify-vm` alone. Only `internal-verify-vm` enables automatic cross-checks. Leave it off when measuring performance.

With `internal-testing`, `internal_testing::backend(&expression)` reports the compile-time backend. Only `Backend::Vm` includes an instruction count.

`internal-filter-profile` enables `internal-testing` and adds per-thread
[filter and tile counters](measurements/vm-profile/README.md#what-the-counters-measure).
Collect counts separately from timings.

All three internal features and their APIs are outside the crate’s SemVer guarantees. Style diagnostics (`Diagnostic`, `Compilation::diagnostics` and `CompiledLayers::compile`) are available without them.

### Property tests

The [layer editor tests](../src/style/edits/tests/sequences.rs) compare each generated batch (layer moves, additions, removals, source and state edits, paint, layout, filter and zoom edits, plus rollback after rejected batches) with a fresh compile. Run the synthetic case with `PROPTEST_CASES=2048 cargo test --locked --lib batches_match_fresh_compilation`. To run the optional replay, set `ML_STYLE_FIXTURES` to a directory containing the public Liberty and Americana snapshots listed in [the benchmark checksums](../benches/styles.sha256). From the VM root, run

```sh
export ML_STYLE_FIXTURES=/path/to/styles
grep -E '  (liberty|americana)\.json$' benches/styles.sha256 | (cd "$ML_STYLE_FIXTURES" && shasum -a 256 -c -)
cargo test --locked --lib batches_on_public_styles -- --ignored
```

Native tests use `proptest` to compare the tree evaluator, intermediate representation and VM on generated numeric and boolean expressions with both object and tag-backed properties. A separate check requires the compiled evaluators to return the expected arithmetic result for each feature in a shared tag table and verifies that the VM produced bytecode. Parser tests check for panics on generated JSON and verify the exact error path after duplicating a stop in a valid nested curve.

Generated color curves check both prepared and lazy palettes against the tree evaluator while revisiting selector arms and zooms. Nested legacy and expression filters check that property and zoom constraints never prune a successful tree evaluation, for both object and tag-backed inputs. The revision tests also exercise the public `Style::to_archive` and `Style::from_archive` round trip with the `archive` feature.

Run a larger sample with `PROPTEST_CASES=4096 cargo test --locked --lib compiler::checks::properties`. On failure, proptest shrinks the input and saves a seed under `proptest-regressions/` for replay.

The matcher properties compare ordered layer hits and their union against individual evaluations while switching tag dictionaries, property representations and filter zooms. The revision properties replay edits through a single compiler and compare the results with fresh compilation, JSON optimization and, with `archive`, serialization and restoration. Run both with `cargo test --locked --all-features --test matcher_properties --test revision_properties`.

For changes to pruning or cache invalidation, run the two analysis suites together.

```sh
cargo test --locked --test constraints_soundness --test dependency_noninterference
```

- [Filter constraints](../tests/constraints_soundness.rs) must keep every
  feature that passes the filter. The suite covers missing and null values,
  floating-point boundaries, legacy filters and analysis limits.
- [Dependencies and keys](../tests/dependency_noninterference.rs) must cover
  every input that can affect the result. The tests vary inputs outside the
  reported sets and check that optimization preserves results without
  introducing dependencies.

## Upstream comparisons

Use Node 26 and the [pinned Style Spec package](../reference/style-spec.json).
Set `PKG` to its installed directory. The [Upstream Oracle workflow](../.github/workflows/upstream-oracle.yml)
records the GL JS revision used for the render and query styles.

### Generated expressions

The [expression property tests](measurements/expression-diff-oracle.md)
check eight expression families and specification invariants offline.
Set `ML_STYLE_SPEC` to run the same suite against the persistent Node oracle
of the expression replay example (`examples/expression_replay/oracle.mjs`).

```sh
ML_STYLE_SPEC="$PKG" PROPTEST_CASES=256 cargo test --locked --release --all-features \
  --test expression_properties --example expression_replay -- --include-ignored
```

The [expression replay example](measurements/expression-replay/README.md)
compares parsing, values and runtime errors with Style Spec JS. It reduces
disagreements to JSONL inputs that can be replayed with the same runner.
Use `--compare --new-only` to report only differences that the
[shared classifier](measurements/expression-replay/README.md#separating-known-differences)
cannot explain. The default comparison reports known differences too.
The [extended comparison](measurements/expression-differential.md) covers
typed and basic generators and shows how to interpret the reports.

### Generated legacy filters and functions

The [legacy replay](measurements/legacy-replay/README.md) uses the same
runner with `--generator filter`, `--generator function` and
`--generator function-convert`. It compares legacy filters with
`featureFilter`, and stop functions with `normalizePropertyExpression` and
`convertFunction` after both sides validate a one-layer style.

```sh
cargo build --locked --release --example expression_replay
ML_STYLE_SPEC="$PKG" target/release/examples/expression_replay \
  --generate 20000 --generator function --seed 1 --compare --new-only > new.jsonl
```

### Generated filters

Set `ML_STYLE_SPEC` to compare the matcher with MapLibre’s `featureFilter`.
This starts Node once per generated case.

```sh
ML_STYLE_SPEC="$PKG" PROPTEST_CASES=256 cargo test --locked --all-features --test matcher_properties
```

### GL JS worker tiles

`cargo test --locked --all-features --test worker_tiles` checks a small [fixture](../tests/compatibility/worker-tiles.json) offline. For a live comparison, supply the GL JS checkout, Style Spec package, local style and uncompressed vector tiles as described in [worker tile comparisons](measurements/worker-tiles.md). This checks ordered layer IDs and matching feature indices within each source layer. With `internal-testing` it also checks each hit across the sorted vertex ranges emitted by GL JS for [lines](measurements/worker-tiles.md#line-bucket-vertex-ranges) and [fills](measurements/worker-tiles.md#fill-bucket-vertex-ranges). Both bucket types have offline fixtures for [sparse state updates](measurements/worker-tiles.md#sparse-feature-state-updates). Set just `ML_GL_JS_ROOT` and `ML_STYLE_SPEC` to check their recorded frames against GL JS without external tiles.

### GL JS integration styles

Set `GL_JS_STYLES` to the directory containing the render and query
`style.json` trees. With only `ML_GL_JS_STYLES`, the Rust tests check
parsing, validation, linting, archive round trips, migration and optimization
idempotence, and layout sharing. The optional `ML_GL_JS_STYLES_MIN` guards
against an incomplete checkout.

For the full comparison, the example below also sets `ML_STYLE_SPEC`.
The [corpus measurements](measurements/strict-corpus-oracle.md) describe
validation, filters, raw and defaulted property values and precision limits.

```sh
ML_STYLE_SPEC="$PKG" ML_GL_JS_STYLES="$GL_JS_STYLES" ML_GL_JS_STYLES_MIN=1900 \
  cargo test --locked --release --all-features --test upstream_corpus -- --nocapture
```

Add `ML_STYLE_SPEC` to compare validation, layout groups, raw and defaulted
values, and mixed layout/paint scans against the pinned Style Spec JS package.
Add `ML_GL_JS_ROOT` to compare text and icon substitution with GL JS's
`src/util/resolve_tokens.ts` using Node 26. See the
[corpus measurements and setup](measurements/strict-corpus-oracle.md#layout-groups-property-scans-and-symbols).

The [symbol fixture](../tests/compatibility/symbol-scan.json) runs offline with
`cargo test --locked --test upstream_corpus symbol_scan`. The scheduled
**Upstream Oracle** workflow runs the full comparisons daily and on manual
dispatch. It also regenerates the symbol fixture and checks the existing
color, migration, layout and filter fixtures for drift. On pull requests and
pushes to main, the `internal-testing internal-verify-vm archive` test job
also sets `ML_STYLE_SPEC`. It runs `expression_properties` and
`matcher_properties` against Style Spec JS with the default case counts.

## Miri

The [weekly Miri workflow](../.github/workflows/miri.yml) exercises archive scalar decoding, cross-thread hash consistency, cache eviction and input counting. It runs a small subset of tests with and without `std`. To reproduce locally, install the nightly toolchain with the `miri` and `rust-src` components and run the workflow's Cargo commands with `RUSTUP_TOOLCHAIN=nightly`.

## Fuzzing

On pull requests and pushes to main, CI runs all four libFuzzer targets on
Ubuntu. To replay a failure, download the `fuzz-input` artifact, extract the
input and set `LIBFUZZER` to the LLVM compiler-rt fuzzer archive.

| Target | CI iterations | Replay command |
| --- | ---: | --- |
| Expression | 50,000 | `node scripts/fuzz.ts /path/to/expression` |
| Style | 10,000 | `FUZZ_TARGET=style node scripts/fuzz.ts /path/to/style` |
| Archive | 10,000 | `FUZZ_TARGET=archive node scripts/fuzz.ts /path/to/archive` |
| Document | 1,000 | `FUZZ_TARGET=document node scripts/fuzz.ts /path/to/document` |

Use Node.js with TypeScript support. The expression and style targets share
one instrumented evaluator build with `internal-verify-vm` and `internal-testing`.
The runner seeds libFuzzer from the expression fixtures, integration styles and
a precision regression case. On macOS with Homebrew LLVM, a local run looks
like this.

```sh
export LIBFUZZER="$(brew --prefix llvm)/lib/clang/23/lib/darwin/libclang_rt.fuzzer_osx.a"
node scripts/fuzz.ts -runs=1000000
```

### Mutation strategies

Both JSON targets default to `FUZZ_MUTATOR=typed`. Half of mutation steps go to libFuzzer.
Of the remaining steps on non-object JSON, three quarters use [type rules](../fuzz/typed.rs)
and one quarter use unrestricted subtree edits. The typed edits select number, boolean,
string or color operands. They can shrink a subtree, wrap it or replace it. They leave
match labels, stop positions and interpolation methods intact when editing a child.
For a dynamic or unrecognized root, the mutator can generate a small fresh expression.
Top-level objects, including legacy stop tables, keep the unrestricted edits.
Invalid syntax and type errors remain part of the search.

Set `FUZZ_MUTATOR=mixed` to combine unrestricted JSON edits and libFuzzer, or
`FUZZ_MUTATOR=raw` for libFuzzer alone. All modes share JSON corpus and replay formats.
The archive and document targets ignore `FUZZ_MUTATOR`. Both mutate bytes
and share an instrumented build with the `archive` feature. Each target
keeps a separate corpus.
Run `node scripts/fuzz.ts --test-mutator` to test the edit rules. With `LIBFUZZER`
set, this also verifies output types using the actual compiler on generated examples
and integration seeds. See the [CPU and coverage comparison](measurements/fuzz-seeds.md#typed-mutations).

For a short local check, start with
`node scripts/fuzz.ts -runs=20000` and `FUZZ_TARGET=style node scripts/fuzz.ts -runs=5000`.
Seed replay counts toward the limit. With a large existing corpus, use `-max_total_time`
to budget by elapsed time.

### Seeds and targets

Both JSON targets use [integration seeds](../fuzz/style-seeds.json) from the MapLibre Style Spec render tests and GL JS 6.15.0 render and query tests. The generator reads pinned commits from local Git repositories. It extracts filters, string-led arrays (including literal arrays) and legacy stop objects from layout and paint. It drops duplicates and inputs over 4096 bytes. See the [coverage measurements](measurements/fuzz-seeds.md).

To check the committed seeds, point `SPEC_REPO` and `GL_JS_REPO` at Git
clones containing the revisions in the [generator](../scripts/collect-fuzz-seeds.ts).
The Style Spec package installed by npm lacks the required history.
Generate a temporary file first so a missing revision leaves the tracked
fixture intact.

```sh
SPEC_REPO=/absolute/path/to/maplibre-gl-style-spec
GL_JS_REPO=/absolute/path/to/maplibre-gl-js
candidate=$(mktemp)
node scripts/collect-fuzz-seeds.ts "$SPEC_REPO" "$GL_JS_REPO" > "$candidate" &&
    diff -u fuzz/style-seeds.json "$candidate"
```

When updating the seeds, review the diff before copying `"$candidate"` to
`fuzz/style-seeds.json`.

The default expression target accepts one JSON expression per input. The runner builds a dictionary of quoted operator names from the fixtures. Successful parses are evaluated at three zoom levels on point, line, polygon and degenerate polygon features. The harness flags a compilation or individual evaluation taking at least one second. Invalid JSON is discarded. The run count includes discarded mutations. The corpus and crash artifacts are stored under `target/fuzz/`.

Set `FUZZ_TARGET=style` to fuzz the paths that evaluate many features or rewrite styles against the tree evaluator. The input is used as a filter, as every line paint value and as a property expression. Filters and paint values are evaluated on object and tag-table properties, including a second table that stores the same values in a different order. The harness checks:

- single filter evaluation, `FilterPlan`, their worker-local scans and internal filter batches against the tree evaluator,
- `PropertyScan` against individual evaluation of six line paint properties,
- an optimized style against the original, and that optimizing again changes nothing,
- dependencies, feature and zoom constancy, `PropertyKeys` and `FilterConstraints` against the observed results.

```sh
FUZZ_TARGET=style node scripts/fuzz.ts -max_total_time=600
```

Set `FUZZ_TARGET=document` to generate [complete style revisions](measurements/fuzz-seeds.md#generated-style-revisions).
Each input describes line layers, their `ref` relationships and edits. The
same generator runs under proptest, which shrinks the input while preserving
valid references. Use the document target to replay the binary artifact.

```sh
FUZZ_TARGET=document node scripts/fuzz.ts -runs=1000
cargo test --locked --all-features --test document_properties
```

The archive target uses the archive feature and starts with a separate corpus
seeded from serialized expressions, filter plans, property keys and styles.
It exercises both raw inputs and inputs with reconstructed headers and checksums.
The smoke run does not establish that an archive is safe to load from an untrusted source.

```sh
FUZZ_TARGET=archive node scripts/fuzz.ts -runs=10000
```

## Checking evaluation invariants

The following checks run in CI. The dedicated Clippy configuration applies only
to the library (both `--all-features` and `--no-default-features`). Use the
aliases in `src/hash.rs` for VM maps and sets so the hash builder is supplied
explicitly. Test oracles and benchmark drivers can continue to use standard
collections.

```sh
CLIPPY_CONF_DIR="$PWD/scripts/vm-lints" cargo clippy --locked --lib --all-features -- -D warnings -D clippy::disallowed_types
CLIPPY_CONF_DIR="$PWD/scripts/vm-lints" cargo clippy --locked --lib --no-default-features -- -D warnings -D clippy::disallowed_types
PROPTEST_CASES=4096 cargo test --locked --features "internal-testing archive" --test filtered_rows
cargo test --locked --features internal-testing --test boundary_soundness
```

The filtered rows tests compare ordered matcher indices (with `internal-testing`) and LayerPlan outputs
with the original tree across a paint rewrite and archive round trip. They
compare premultiplied color channels bit for bit and check Unicode split/join
against literal replacement for nonempty delimiters.

### Kani proofs

Install [Kani](https://model-checking.github.io/kani/install-guide.html) once at the version pinned in CI. The library and regular tests do not require it.

```sh
cargo install --locked kani-verifier --version 0.69.0
cargo kani setup
cargo kani --lib --features archive -j 2 --output-format terse
```

The `kani` CI job runs on pushes to `main` and pull requests that change the archive codec, compiler, constraints, expressions, value helpers, root Cargo manifest or lockfile, or CI workflow. The [proofs](measurements/numeric-cuts.md) cover numeric pruning, range tables with up to four cuts, bytecode operands, filter masks, packed dictionary keys, canonical LEB128 scalar encoding and JavaScript numeric rounding and extrema. Use `--harness zoom_bounds` to run just the zoom proof. Keep the boundary tests for complete range tables, storage and evaluation.

## Updating the Style Spec

The fixtures and [`reference/v8.json`](../reference/v8.json) (unmodified) come from [MapLibre Style Spec](https://github.com/maplibre/maplibre-style-spec/tree/fc5c84c8a11357985d7be1004a894d9fc816c6ba) at the same commit. See [the upstream license](../LICENSE). A normal build needs only Rust.

The **Refresh Style Spec** workflow checks the npm latest release daily at 04:23 UTC
and on manual runs from main. It uses the release's gitHead for the upstream
checkout and opens one PR per revision. Failed workspace tests leave a draft.
Successful updates are eligible for [automatic merging](benchmarks.md#automatic-merging)
once GitHub runs the PR checks. If generation fails,
inspect the failed run for upstream changes requiring manual support.
The repository must allow GitHub Actions to create pull requests.

To reproduce in a clean checkout, set `SPEC` to the upstream checkout at the
[recorded revision](../reference/style-spec.json) and install its matching npm
release with Node 26. The filter syntax corpus has its own GL JS pin and stays
on the separate update procedure above.

```sh
version=$(node -p "require('./reference/style-spec.json').version")
npm install --prefix target/oracle --ignore-scripts --no-save --package-lock=false "@maplibre/maplibre-gl-style-spec@$version"
bash scripts/refresh-style-spec.sh "$SPEC" target/oracle/node_modules/@maplibre/maplibre-gl-style-spec
cargo test --locked --workspace --all-features
```

CI regenerates both tables and compares them with the checked-in files. The key generator checks the full list of layer types in `layer.type.values`. Add new kinds to `layerTypes` and review their layout, paint and source requirements before regenerating. The tests also check the generated property slots and evaluate the bundled examples for light, sky, terrain and projection.

### Style validation fixtures

The document tests compare field diagnostics with the local JavaScript validator
from the [pinned Style Spec](../reference/style-spec.json). The script checks the reference
bytes before generating cases. Use the package directory that contains both
`src/reference/v8.json` and the built entry point. Source names use bracket
notation in Rust and dot notation in the upstream cases. Set `PKG` to that
package and `SPEC` to the pinned source checkout. For integration documents in
`test/integration/style-spec/tests`, compare acceptance using only errors.
Warnings do not prevent GL JS from loading a style.

The generator also checks each root field, source, layer and individual
paint or layout declaration in isolation. It retains the layer source and
supplies local glyph and sprite URLs. This catches errors hidden by other
invalid fields in the same document. The 52 documents at this revision yield
618 isolated cases. The test `isolated_upstream_fields_match_validation_outcomes`
lists each extra acceptance by fixture name and path. Review both new and
disappearing differences when updating the fixtures.

```sh
node scripts/validation-fixtures.ts "$PKG" "$SPEC" > tests/compatibility/validation.json
cargo test --locked --test validate_document
```
