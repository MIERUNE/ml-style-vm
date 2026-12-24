# Releasing ml-style-vm

The library is already [published on crates.io](https://crates.io/crates/ml-style-vm). The CLI shares the lockfile and has `publish = false`. The [Release workflow](../.github/workflows/release-plz.yml) runs on pushes to `main` in `MIERUNE/ml-style-vm`.

## Review the release PR

Ordinary pushes to `main` update the release PR. Reserve the `release-plz-` branch prefix for these PRs. With [`release_always = false`](../release-plz.toml), merging a release PR triggers publication.

Write and organize the release notes by hand under `## [Unreleased]` in [`CHANGELOG.md`](../CHANGELOG.md). Before a release, edit them on `main` into a short summary for users of the previous release: merge related entries, drop internal changes and mark breaking changes. Do not paste commit lists or generated notes. release-plz adds only the version header, and that section becomes the GitHub release notes.

1. Wait for the intended changes to reach `main` and for the release PR to refresh. Check the version in `Cargo.toml` and `Cargo.lock`, the changelog and the migration notes for breaking changes. Check that the comparison link starts at the previous tag or, for the untagged 0.1.0 release, [its release commit](https://github.com/MIERUNE/ml-style-vm/tree/bcfa61528823a4afbc9ce692c0e20c4676969fa8).
2. Review CI for the current release commit. A PR opened by GitHub Actions may require manual approval to run CI.
3. From a clean checkout of the release PR, inspect the file list, build the package and run the [packaged crate checks](development.md#tests-and-generated-data) with Node 26. Run the workspace tests and publication dry run as well.

```sh
cargo package -p ml-style-vm --locked --list
cargo package -p ml-style-vm --locked
node scripts/test-package.ts
cargo test --workspace --all-features --locked
cargo publish -p ml-style-vm --locked --dry-run
```

## Verify publication

After merging the release PR, check the Release workflow on the merge commit. It repeats the tests and dry run before publishing. Confirm that the expected version appears on crates.io and that the [GitHub release](https://github.com/MIERUNE/ml-style-vm/releases) and `vX.Y.Z` tag match it. The SemVer job uses this tag format to find a baseline.

If a step fails, check which of the crate, tag and GitHub release already exist before retrying the failed run. A published crate version cannot be overwritten.
