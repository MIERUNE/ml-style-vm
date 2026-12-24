#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dir=$(cd "$1" && pwd)
tiles=("$dir"/*20261220_080001_pt%2F14%2F{14549,14550}%2F{6451,6452,6453}.pbf
       "$dir"/*20261220_080001_pt%2F14%2F{8802,8803}%2F{5374,5375,5376}.pbf)
[[ ${#tiles[@]} == 12 ]]
for tile in "${tiles[@]}"; do test -f "$tile"; done
work=$(mktemp -d)
echo "$work"
git archive 0f1f175 | tar xf - -C "$work"
cd "$work"
cp "$here/probe.rs" examples/id_probe.rs
build=(cargo +1.100 build --release --offline --locked --example id_probe --features internal-testing)
RUSTFLAGS='-C target-feature=+simd128' "${build[@]}" --target wasm32-wasip1
"${build[@]}"
for i in {1..3}; do
    node --no-warnings --no-liftoff --no-wasm-lazy-compilation "$here/runner.mjs" \
        target/wasm32-wasip1/release/examples/id_probe.wasm "$dir" "${tiles[@]}" > "wasm$i.csv"
    target/release/examples/id_probe "${tiles[@]}" > "native$i.csv"
done
python3 "$here/report.py"
