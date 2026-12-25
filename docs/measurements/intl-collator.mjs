// Compare the two Wasm examples built in intl-collator.md.
import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {readFileSync} from 'node:fs';

function median(values) {
    const sorted = values.toSorted((a, b) => a - b);
    const mid = Math.floor(sorted.length / 2);
    return sorted.length % 2 ? sorted[mid] : (sorted[mid - 1] + sorted[mid]) / 2;
}

function sample(paths) {
    const calls = 10_000;
    const run = paths.map(path => new WebAssembly.Instance(new WebAssembly.Module(readFileSync(path))).exports.run);
    return Array.from({length: 8}, (_, index) => {
        const expected = run[0](index, 1) * calls;
        const times = [[], []];
        for (let round = 0; round < 24; round++) {
            for (const i of [round % 2, 1 - round % 2]) {
                const start = performance.now();
                const result = run[i](index, calls);
                const elapsed = performance.now() - start;
                assert.equal(result, expected);
                if (round >= 5) times[i].push(elapsed * 1e6 / calls);
            }
        }
        return times.map(median);
    });
}

const [node, script, base, head, mode] = process.argv;
if (!head) throw new Error('Usage: node intl-collator.mjs base.wasm head.wasm');
if (mode === '--sample') {
    console.log(JSON.stringify(sample([base, head])));
} else {
    const pairs = Array.from({length: 6}, (_, i) => {
        const paths = i % 2 ? [head, base] : [base, head];
        const rows = JSON.parse(execFileSync(node, [script, ...paths, '--sample'], {encoding: 'utf8'}));
        return i % 2 ? rows.map(row => row.reverse()) : rows;
    });
    console.log('case  base(ns)  head(ns)  change(%)  faster/6');
    for (const i of pairs[0].keys()) {
        const rows = pairs.map(pair => pair[i]);
        const values = [0, 1].map(j => median(rows.map(row => row[j])));
        values.push(median(rows.map(([a, b]) => 100 * (b / a - 1))));
        console.log(i, ...values.map(n => n.toFixed(1)), rows.filter(([a, b]) => b < a).length);
    }
}
