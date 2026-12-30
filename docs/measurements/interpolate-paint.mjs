// Each argument is the native executable with a sibling .wasm file.
import {execFileSync} from 'node:child_process';
import {resolve} from 'node:path';
import {changes, measurePairs, parse, wasmRunner, wasmSizes} from '../../scripts/bench.ts';

const paths = process.argv.slice(2).map(p => resolve(p));
if (paths.length !== 2) throw new Error('Expected two executable paths, baseline first');
const native = path => () => ({times: parse(execFileSync(path, {encoding: 'utf8'})), pages: 0});
const wasm = path => wasmRunner(path + '.wasm', () => {
    const {user, system} = process.threadCpuUsage();
    return (user + system) / 1000;
});
const median = a => {
    a.sort((x, y) => x - y);
    return (a[Math.floor((a.length - 1) / 2)] + a[Math.floor(a.length / 2)]) / 2;
};

console.log('Wasm bytes', paths.map(p => wasmSizes(p + '.wasm')));
for (const [mode, run] of [['native', native], ['+simd128', wasm]]) {
    const {results, memory} = measurePairs(mode, ...paths.map(run));
    if (mode !== 'native') console.log('Peak module pages', memory);
    const significant = new Set(changes(results).map(change => change.name));
    console.log('Case, baseline ms, candidate ms, paired change %, meets reporting thresholds');
    for (const [name, pairs] of results) {
        const times = ['base', 'head'].map(key => median(pairs.map(p => p[key])).toFixed(3));
        const delta = median(pairs.map(p => 100 * (p.head / p.base - 1)));
        console.log(name, ...times, delta.toFixed(1), significant.has(name));
    }
}
