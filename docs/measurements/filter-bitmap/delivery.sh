#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
data=$(cd "$1" && pwd)
tiles=("$data"/cache/*20261220_080001_pt%2F14%2F{14549,14550}%2F{6451,6452,6453}.pbf
       "$data"/cache/*20261220_080001_pt%2F14%2F{8802,8803}%2F{5374,5375,5376}.pbf)
[[ ${#tiles[@]} == 12 ]]
for tile in "${tiles[@]}"; do test -f "$tile"; done
work=$(mktemp -d)
echo "$work"
git archive 0f1f175 | tar xf - -C "$work"
cd "$work"
mkdir -p examples/delivery
cp "$here/delivery.rs" examples/delivery/mod.rs
# Use the original probe's input validation and compiler, replacing only its timing loop.
sed '/^        for r in 0\.\.48 {/,$d' "$here/probe.rs" > examples/bm_delivery.rs
cat >> examples/bm_delivery.rs <<'RS'
        drop(cached);
        let ids: Vec<_> = layers.iter().map(|l| l.id()).collect();
        delivery::measure(&doc, name, &tiles, &ctx, &plans[1], &ids);
    }
}
mod delivery;
RS
build=(cargo +1.100 build --release --offline --locked --example bm_delivery --features internal-testing)
RUSTFLAGS='-C target-feature=+simd128' "${build[@]}" --target wasm32-wasip1
"${build[@]}"
for i in {1..3}; do
    node --no-warnings --no-liftoff --no-wasm-lazy-compilation "$here/../filter-specialization/runner.mjs" \
        target/wasm32-wasip1/release/examples/bm_delivery.wasm "$data" "${tiles[@]}" > "delivery-wasm$i.csv"
    target/release/examples/bm_delivery "$data/styles" "${tiles[@]}" > "delivery-native$i.csv"
done
python3 "$here/report.py" delivery
