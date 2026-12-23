#!/bin/sh
# From the VM checkout, supply a local renderer checkout and the Chicago MVT directory.
set -eu
if [ "$#" -lt 2 ] || [ "$#" -gt 3 ] || [ "${3-multi}" != multi ]; then
    echo "usage: sh run.sh RENDERER_DIR CHICAGO_DIR [multi]" >&2
    exit 2
fi
here=$(cd "$(dirname "$0")" && pwd)
renderer=$(cd "$1" && pwd)
tiles=$(cd "$2" && pwd)
work=$(mktemp -d)
work=$(cd "$work" && pwd)
echo "Working directory: $work"
mkdir "$work/frames" "$work/vm" "$work/results"
vm=fc0a758aee414594edb06dd8f89197eb37bb89c4
rows=10669
if [ "$#" -eq 3 ]; then
    vm=HEAD
    rows=32926
fi
git -C "$here/../../.." archive "$vm" \
    Cargo.toml Cargo.lock src cli reference tests examples benches README.md \
    docs/usage.md docs/style-tools.md > "$work/vm.tar"
git -C "$renderer" archive 1387a0c1191f255c46ef1f8b16d7b633c7f01b40 \
    Cargo.toml Cargo.lock crates/core/Cargo.toml crates/core/src > "$work/renderer.tar"
tar xf "$work/vm.tar" -C "$work/vm"
tar xf "$work/renderer.tar" -C "$work/frames"
cd "$work/frames"
git apply "$here/renderer.patch"
mkdir -p crates/core/src/bin
if [ "$vm" = HEAD ]; then
    # Keep the same driver and timings, changing only the style.
    {
        sed '/^fn style/,$d' "$here/paint_frame.rs"
        cat "$here/multilayer.rs"
        sed -n '/^fn main/,$p' "$here/paint_frame.rs"
    } > crates/core/src/bin/paint_frame.rs
else
    cp "$here/paint_frame.rs" crates/core/src/bin/
fi
cp "$here/paint_probe.rs" crates/core/src/
export CARGO_TARGET_DIR="$work/frames/target"
# Resolve the reduced workspace and local VM dependency before locking the builds.
cargo +1.100 check --offline --lib -j3
cargo +1.100 build --locked --offline --release -j3 --bin paint_frame
RUSTFLAGS='-C target-feature=+simd128' cargo +1.100 build --locked --offline \
    --release -j3 --bin paint_frame --target wasm32-wasip1
for trial in 1 2 3 4; do
    if [ $((trial % 2)) = 1 ]; then set -- native wasm; else set -- wasm native; fi
    for engine in "$@"; do
        out="$work/results/$engine-$trial.csv"
        if [ "$engine" = native ]; then
            target/release/paint_frame "$tiles" > "$out"
        else
            node --no-liftoff --no-wasm-lazy-compilation "$here/replay.mjs" \
                target/wasm32-wasip1/release/paint_frame.wasm "$tiles" > "$out"
        fi
    done
done
python3 "$here/summarize.py" "$work/results" "$rows"
