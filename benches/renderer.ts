import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {createRequire} from 'node:module';
import {deepStrictEqual, ok} from 'node:assert';
import {buildBenchmark} from './support/build.ts';

const [dir, file, source, z, ...tiles] = process.argv.slice(2);
const zoom = Number(z);
if (!tiles.length || !Number.isInteger(zoom)) throw Error('Usage: node benches/renderer.ts SPEC STYLE SOURCE ZOOM TILE...');
const load = (path: string) => JSON.parse(readFileSync(path, 'utf8'));
const version = load(resolve(dir, 'package.json')).version;
deepStrictEqual(version, '27.6.0');
const {featureFilter, normalizePropertyExpression, latest} = createRequire(import.meta.url)(resolve(dir));
const style = load(file);
ok(!style.state, 'Global state is unsupported');
const warmup = tiles.length === 1 ? 80 : 5,
    rounds = tiles.length === 1 ? 61 : 15;
const globals = {zoom};
type Feature = {type: number; id?: number; properties: Record<string, unknown>};
type Expr = {evaluate: (globals: {zoom: number}, f?: Feature) => unknown};
type Layer = {id: string; filter: number; fixed: Expr[]; dynamic: Expr[]};
type Group = {
    features: Feature[];
    filters: ((g: typeof globals, f: Feature) => boolean)[];
    layers: Layer[];
    keys: string[];
};
const prepared = new Map<string, Group>();
const groups = new Map<string, unknown[]>();
for (const layer of style.layers) {
    const name = layer['source-layer'];
    ok(!Array.isArray(layer.layout?.visibility), 'Dynamic visibility is unsupported');
    if (
        layer.source !== source ||
        !name ||
        zoom < layer.minzoom ||
        zoom >= layer.maxzoom ||
        layer.layout?.visibility === 'none'
    )
        continue;
    if (!prepared.has(name)) {
        prepared.set(name, {features: [], filters: [], layers: [], keys: []});
        groups.set(name, []);
    }
    const group = prepared.get(name)!;
    const key = JSON.stringify(layer.filter ?? true);
    if (!group.keys.includes(key)) {
        const predicate = featureFilter(layer.filter, layer.id);
        ok(!predicate.needGeometry, layer.id);
        group.keys.push(key);
        group.filters.push(predicate.filter);
    }
    const row: Layer = {id: layer.id, filter: group.keys.indexOf(key), fixed: [], dynamic: []};
    const desc = {id: layer.id, fixed: [] as string[][], dynamic: [] as string[][]};
    for (const section of ['paint', 'layout']) {
        for (const [name, value] of Object.entries(layer[section] ?? {})) {
            const spec = latest[section + '_' + layer.type]?.[name];
            if (!['number', 'color', 'formatted'].includes(spec?.type)) continue;
            const expr = normalizePropertyExpression(value, layer.id + '.' + name, spec);
            const bucket = ['constant', 'camera'].includes(expr.kind) ? 'fixed' : 'dynamic';
            row[bucket].push(expr);
            desc[bucket].push([section, name]);
        }
    }
    group.layers.push(row);
    groups.get(name)!.push(desc);
}

const active: Group[][] = tiles.map(() => []);
function filter(g: Group) {
    return g.filters.map((test) => {
        const matches: number[] = [];
        for (let i = 0; i < g.features.length; i++) if (test(globals, g.features[i])) matches.push(i);
        return matches;
    });
}
function compare(a: any, b: any, path: string) {
    if (a === b || (Number.isNaN(a) && Number.isNaN(b))) return;
    if (
        Number.isFinite(a) &&
        Number.isFinite(b) &&
        Math.abs(a - b) <= 1e-8 * Math.max(1, Math.abs(a), Math.abs(b))
    )
        return;
    if (a && b && typeof a === 'object' && typeof b === 'object') {
        deepStrictEqual(Object.keys(a).sort(), Object.keys(b).sort(), path);
        for (const k of Object.keys(a)) compare(a[k], b[k], path + '.' + k);
        return;
    }
    throw Error(path + ' ' + JSON.stringify(a) + ' vs ' + JSON.stringify(b));
}
const dynamicOutputs = {number: 0, color: 0, formatted: 0, string: 0, other: 0};
let count = 0,
    outputs = 0;
const expected: unknown[] = [];
const sink: unknown[] = [];
function verify(tile: number, name: string, features: Feature[], rows: any[]) {
    const g = {...prepared.get(name)!, features};
    for (const f of features) if (f.id === null) delete f.id;
    active[tile].push(g);
    const matches = filter(g);
    deepStrictEqual(g.layers.length, rows.length);
    g.layers.forEach(({id, filter, fixed, dynamic}, i) => {
        const ids = matches[filter];
        deepStrictEqual(ids, rows[i][0], id);
        count += ids.length;
        outputs += fixed.length + dynamic.length * ids.length;
        compare(
            fixed.map((e) => e.evaluate(globals)),
            rows[i][1],
            id,
        );
        deepStrictEqual(rows[i][2].length, dynamic.length ? ids.length : 0);
        expected.push(...rows[i][1]);
        for (const row of rows[i][2]) expected.push(...row);
        sink.length = expected.length;
        // Inventory verified per-feature results outside the timed loops.
        for (const row of rows[i][2]) {
            for (const value of row) {
                if (typeof value === 'number') dynamicOutputs.number++;
                else if (value?.sections) dynamicOutputs.formatted++;
                else if (typeof value?.r === 'number') dynamicOutputs.color++;
                else if (typeof value === 'string') dynamicOutputs.string++;
                else dynamicOutputs.other++;
            }
        }
        if (dynamic.length)
            ids.forEach((index, j) =>
                compare(
                    dynamic.map((e) => e.evaluate(globals, features[index])),
                    rows[i][2][j],
                    id + '/' + index,
                ),
            );
    });
}

const raw = tiles.map((path) => readFileSync(path));
const tileSizes = raw.map((tile) => tile.length);
const header = Buffer.from(
    JSON.stringify({style, source, zoom, tileSizes, groups: Array.from(groups, ([name, layers]) => ({name, layers}))}),
);
const bytes = Buffer.concat([header, ...raw]);
const mod = new WebAssembly.Module(buildBenchmark('renderer', '+simd128', 'internal-testing'));
const samples: number[][] = [];
let js: number[] = [];

// Only the preflight call transfers features and outputs across engines.
const instance = new WebAssembly.Instance(mod, {
    bench: {
        read(ptr: number, len: number) {
            new Uint8Array((instance.exports.memory as WebAssembly.Memory).buffer, ptr, len).set(bytes);
        },
        verify(tile: number, ptr: number, len: number) {
            const data = Buffer.from((instance.exports.memory as WebAssembly.Memory).buffer, ptr, len);
            const [name, features, rows] = JSON.parse(data.toString());
            verify(tile, name, features, rows);
        },
        now: () => performance.now(),
        javascript() {
            ok(count && outputs, 'No matching workload');
            let written = 0, filterTime = 0, total = 0;
            for (const tile of active) {
                const start = performance.now();
                const matches = tile.map(filter);
                const split = performance.now();
                for (let i = 0; i < tile.length; i++) {
                    const g = tile[i];
                    for (const layer of g.layers) {
                        for (const e of layer.fixed) sink[written++] = e.evaluate(globals);
                        if (layer.dynamic.length)
                            for (const id of matches[i][layer.filter]) {
                                for (const e of layer.dynamic) sink[written++] = e.evaluate(globals, g.features[id]);
                            }
                    }
                }
                total += performance.now() - start;
                filterTime += split - start;
            }
            // Consume every output outside the timed region, including warmups.
            deepStrictEqual(written, outputs);
            for (let i = 0; i < written; i++) compare(sink[i], expected[i], 'JS output');
            js = [filterTime, total - filterTime, total];
        },
        sample(filter: number, total: number) {
            samples.push([...js, filter, total - filter, total]);
        },
    },
});
(instance.exports.run as Function)(bytes.length, header.length, warmup, rounds);

const inputs = active.flat();
console.log({
    version,
    node: process.version,
    v8: process.versions.v8,
    tiles: tiles.length,
    features: inputs.reduce((n, g) => n + g.features.length, 0),
    groups: inputs.length,
    layers: inputs.reduce((n, g) => n + g.layers.length, 0),
    matches: count,
    outputs,
    dynamicOutputs,
});
const trials = samples.slice(warmup);
const median = (values: number[]) => values.sort((a, b) => a - b)[Math.floor(values.length / 2)].toFixed(3);
const unit = tiles.length === 1 ? 'tile' : 'traversal';
console.log(`| ms/${unit} | Filter | Property | Total |\n|---|---:|---:|---:|`);
for (const [name, start] of [
    ['GL JS', 0],
    ['Wasm SIMD', 3],
] as const) {
    console.log('| ' + name + ' | ' + [0, 1, 2].map((i) => median(trials.map((s) => s[start + i]))).join(' | ') + ' |');
}
console.log('Paired speedup', median(trials.map((s) => s[2] / s[5])));
