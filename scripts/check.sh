#!/usr/bin/env bash
# Local checks and the corresponding CI steps. Keep platform setup in the workflows.
set -euo pipefail

usage() {
    echo "Usage: $0 {quick|full|kani|downstream PATH|docs|bench|lint|rustdoc|no-std|test [FEATURES]}" >&2
    exit 2
}

root=$(cd "$(dirname "$0")/.." && pwd)
if [[ ${1:-} == downstream ]]; then
    [[ $# == 2 ]] || usage
    exec python3 "$root/scripts/check-downstream.py" "$2"
fi
cd "$root"

check_bench() {
    node --test scripts/bench.test.ts scripts/auto-merge.test.mjs
}

check_docs() {
    node --test scripts/docs.test.mjs
    python3 scripts/check-okf.py
}

check_lints() {
    cargo fmt --all --check
    cargo clippy --manifest-path cli/Cargo.toml --locked --all-targets -- -D warnings
    cargo test --manifest-path cli/Cargo.toml --locked
    cargo clippy --locked --all-targets -- -D warnings
    cargo clippy --locked --all-targets --all-features -- -D warnings -D unnameable_types -D private_interfaces -D private_bounds
    (
        export CLIPPY_CONF_DIR="$root/scripts/vm-lints"
        cargo clippy --locked --lib --all-features -- -D warnings -D clippy::disallowed_types
        cargo clippy --locked --lib --no-default-features -- -D warnings -D clippy::disallowed_types
    )
    cargo clippy --locked --lib --all-features --target wasm32-unknown-unknown -- -D warnings
}

check_rustdoc() {
    RUSTDOCFLAGS="-D warnings -D missing-docs" cargo doc --locked --no-deps --all-features
}

check_tests() {
    cargo test --locked ${1:+--features "$1"}
}

check_no_std() {
    # Build without dev-dependencies first so they cannot implicitly enable std.
    for features in "" archive intl,archive; do
        cargo build --locked --lib --no-default-features --target thumbv7em-none-eabihf \
            ${features:+--features "$features"}
    done
    cargo test --locked --no-default-features
    cargo test --locked --no-default-features --features intl-number,archive --test fixed_number
}

[[ $# == 1 || ( ${1:-} == test && $# == 2 ) ]] || usage
case "$1" in
    quick)
        cargo fmt --all --check
        node --test scripts/docs.test.mjs
        check_bench
        cargo test --locked --lib
        ;;
    full)
        check_docs
        check_bench
        check_lints
        check_rustdoc
        check_tests
        cargo test --locked --all-features
        check_no_std
        ;;
    docs) check_docs ;;
    bench) check_bench ;;
    lint) check_lints ;;
    rustdoc) check_rustdoc ;;
    no-std) check_no_std ;;
    test) check_tests "${2:-}" ;;
    kani) cargo kani --lib --features archive -j 2 --output-format terse ;;
    *) usage ;;
esac
