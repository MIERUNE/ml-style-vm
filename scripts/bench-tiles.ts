// Compare both crates with one harness. This report has no auto-merge output.
import {execFileSync} from 'node:child_process';
import {createHash} from 'node:crypto';
import {appendFileSync, mkdtempDisposableSync, readFileSync, writeFileSync} from 'node:fs';
import {cpus, tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {build, measurePairs, parse, prepare, timingTable, wasmRunner, wasmSizes} from './bench.ts';
import {wasmModes} from './wasm-build.ts';

const root = resolve(import.meta.dirname, '..');
const revision = (dir: string) => execFileSync('git', ['rev-parse', 'HEAD'], {cwd: dir, encoding: 'utf8'}).trim();

function checkout(source: string, dir: string) {
    if (prepare(source, dir)) throw Error('The baseline must support FilterGroup');
    const manifest = join(dir, 'Cargo.toml');
    if (!/^name = "tiles"$/m.test(readFileSync(manifest, 'utf8'))) {
        appendFileSync(manifest, '\n[[bench]]\nname = "tiles"\nharness = false\n');
    }
    return dir;
}

function nativeRunner(path: string) {
    return () => ({times: parse(execFileSync(path, ['--bench'], {encoding: 'utf8'})), pages: 0});
}

export function inputHash() {
    const hash = createHash('sha256');
    for (const path of ['benches/tiles.rs', 'benches/support/tiles.rs', 'benches/support/timing.rs']) {
        hash.update(readFileSync(join(root, path)));
    }
    return hash.digest('hex');
}

if (import.meta.main) {
    if (process.argv.length !== 4) throw Error('Usage: node scripts/bench-tiles.ts <base> <output.json>');
    const base = resolve(process.argv[2]);
    const baseSha = revision(base);
    const headSha = revision(root);
    using temp = mkdtempDisposableSync(join(tmpdir(), 'vm-tiles-'));
    const dirs = [checkout(base, join(temp.path, 'base')), checkout(root, join(temp.path, 'head'))];
    const summary = ['# Tile replay (informational)', ''];
    const lanes = [];
    for (const mode of ['native', ...wasmModes] as const) {
        const binaries = dirs.map(dir => build(dir, mode === 'native' ? 'default' : mode, false, ['tiles'])[0]);
        const run = mode === 'native' ? nativeRunner : wasmRunner;
        const ab = measurePairs(mode, run(binaries[0]), run(binaries[1]));
        const aa = measurePairs(mode, run(binaries[1]), run(binaries[1]));
        if (ab.results.size !== 26 || ab.results.size !== aa.results.size ||
            [...ab.results.keys()].some(key => !aa.results.has(key))) throw Error('Incomplete tile replay');
        const {lines} = timingTable(ab.results, baseSha.slice(0, 10), headSha.slice(0, 10), mode);
        const controls = timingTable(aa.results, 'head', 'head', 'A/A').rows;
        summary.push(...lines, '', controls.length
            ? 'Unstable A/A metrics (same binary): ' + controls.map(r => r.name).join(', ')
            : 'No A/A warnings.', '');
        const sizes = mode === 'native' ? undefined : binaries.map(wasmSizes);
        lanes.push({mode, sizes, pages: mode === 'native' ? undefined : ab.memory,
            pairedNs: Object.fromEntries(ab.results), controlNs: Object.fromEntries(aa.results)});
    }
    const record = {schema: 1, baseSha, headSha, harness: inputHash(), date: new Date().toISOString(),
        rustc: execFileSync('rustc', ['-Vv'], {encoding: 'utf8'}), node: process.version, cpu: cpus()[0]?.model,
        eagerOptimized: process.execArgv.includes('--no-liftoff') && process.execArgv.includes('--no-wasm-lazy-compilation'),
        profile: 'release', pairOrder: 'base first on even zero-based indices', lanes};
    writeFileSync(process.argv[3], JSON.stringify(record) + '\n');
    console.log(summary.join('\n'));
    if (process.env.GITHUB_STEP_SUMMARY) appendFileSync(process.env.GITHUB_STEP_SUMMARY, summary.join('\n'));
}
