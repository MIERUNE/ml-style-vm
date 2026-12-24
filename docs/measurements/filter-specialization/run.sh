#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C
here=$(cd "$(dirname "$0")" && pwd)
data=$(cd "${1:?expected directory containing styles and cache}" && pwd)
tiles=("$data"/cache/*20261220_080001_pt%2F14%2F{14549,14550}%2F{6451,6452,6453}.pbf
       "$data"/cache/*20261220_080001_pt%2F14%2F{8802,8803}%2F{5374,5375,5376}.pbf)
[[ ${#tiles[@]} == 12 ]]
for tile in "${tiles[@]}"; do test -f "$tile"; done
work=$(mktemp -d)
echo "Results in $work"
git archive 0f1f175 > "$work/tree.tar"
cd "$work"
for tag in base trial; do
    mkdir "$tag"
    tar xf tree.tar -C "$tag"
    (
        cd "$tag"
        if [[ $tag == trial ]]; then patch -p1 < "$here/trial.patch"; fi
        cp "$here/probe.rs" examples/dispatch_probe.rs
        build() { cargo +1.100 build --locked --offline --release "$@"; }
        build --example dispatch_probe --features internal-filter-profile
        cp target/release/examples/dispatch_probe "../$tag-count"
        build --example dispatch_probe --features internal-testing
        cp target/release/examples/dispatch_probe "../$tag-native"
        export RUSTFLAGS='-C target-feature=+simd128'
        build --target wasm32-wasip1 --example dispatch_probe --features internal-testing
        cp target/wasm32-wasip1/release/examples/dispatch_probe.wasm "../$tag.wasm"
        ML_STYLE_BENCH_SAMPLE=1 build --bench styles --target wasm32-unknown-unknown --message-format=json |
            python3 -c 'import sys, json, shutil
for line in sys.stdin:
    x = json.loads(line)
    if x.get("executable") and x["target"]["name"] == "styles":
        shutil.copy(x["executable"], sys.argv[1])' "../$tag-styles.wasm"
    )
    for tile in "${tiles[@]}"; do "./$tag-count" "$data/styles" "$tile"; done > "$tag-check.csv"
done
for i in {1..6}; do
    if ((i % 2)); then order=(base trial); else order=(trial base); fi
    for tag in "${order[@]}"; do
        node --no-warnings --no-liftoff --no-wasm-lazy-compilation "$here/runner.mjs" \
            "$tag.wasm" "$data" "${tiles[@]}" > "$tag.wasm-$i.csv"
    done
    for tag in "${order[@]}"; do
        "./$tag-native" "$data/styles" "${tiles[@]}" > "$tag-native-$i.csv"
    done
done
python3 "$here/report.py"
