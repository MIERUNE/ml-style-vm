#!/bin/bash
cd "$(git rev-parse --show-toplevel)"
export LIBFUZZER="${LIBFUZZER:?set LIBFUZZER}"
out=${OUT:-carry.txt}; : > "$out"; logs=${LOGS:-carry-logs}; mkdir -p "$logs"
for m in S6-downcase-ascii T1-tree-rem V1-vm-rem; do
  f=$(python3 docs/measurements/mutation-check/mutants.py $m)
  for mode in fresh carry; do
    rm -rf target/fuzz/corpus target/fuzz/crash-*
    hit=none
    for seed in 1 2 3 4 5 6 7 8 9 10; do
      [ $mode = fresh ] && rm -rf target/fuzz/corpus
      node scripts/fuzz.ts -runs=50000 -seed=$seed > "$logs/$m-$mode-$seed.log" 2>&1; rc=$?
      if [ $rc -ne 0 ]; then hit=$seed; [ $mode = carry ] && break; echo "$m $mode seed=$seed DETECTED" >> $out; fi
    done
    echo "$m $mode first=$hit corpus=$(ls target/fuzz/corpus 2>/dev/null | wc -l)" >> $out
  done
  git checkout -q -- $f
done
echo ALLDONE >> $out
