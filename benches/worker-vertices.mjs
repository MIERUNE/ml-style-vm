// Compare a fresh PaintScan per bucket with a retained scan per layer.
// Run from the repository root with ML_GL_JS_ROOT and ML_STYLE_SPEC.
import {strict as assert} from 'node:assert';
import {readFileSync} from 'node:fs';
import {buildBenchmark} from './support/build.ts';
import {decodeTile, derefLayers, load, workerModule} from '../scripts/worker-gl-js.mjs';

const [styleFile, ...files] = process.argv.slice(2);
assert(files.length, 'Usage: node benches/worker-vertices.mjs STYLE.json Z14.mvt ...');
const warmup = Number(process.env.WARMUP ?? 4);
const rounds = Number(process.env.ROUNDS ?? 11);
assert(Number.isInteger(warmup) && warmup >= 0 && Number.isInteger(rounds) && rounds > 0);
const source = 'openmaptiles', zoom = 14;
const {build, EvaluationParameters, StyleLayerIndex, properties} = await workerModule({buckets: true});
const style = load(styleFile);
assert(style.sources[source]?.type === 'vector' && !style.state && !style.sources[source].promoteId);
const layers = derefLayers(style.layers).filter(l =>
    l.source === source && (l.type === 'line' || l.type === 'fill') &&
    l.layout?.visibility !== 'none' && zoom >= (l.minzoom ?? 0) && zoom < (l.maxzoom ?? 24) &&
    !l.paint?.[l.type + '-pattern']);
assert(layers.length, 'No visible line or fill layers');
const names = [...new Set(layers.map(l => l['source-layer']))];

function prepare(specs) {
    const index = new StyleLayerIndex(specs);
    const families = Object.values(index.familiesBySource[source]).flat();
    for (const layer of families.flat()) {
        assert(!layer.isHidden(zoom, true) && !layer._featureFilter.needGeometry && !layer._featureFilter.needCamera);
        layer.recalculate(new EvaluationParameters(zoom), []);
    }
    return families;
}

const families = prepare(layers);
// The guest performs filtering and stable sorting. Preserve original family
// membership even when removing those two inputs coalesces GL JS layouts.
const geometryLayers = prepare(layers.map(({filter, layout = {}, ...layer}) => ({
    ...layer, layout: Object.fromEntries(Object.entries(layout).filter(([k]) => k !== layer.type + '-sort-key')),
}))).flat();
const byId = new Map(geometryLayers.map(l => [l.id, l]));
const geometryFamilies = new Map(families.map(f => [f[0].id, f.map(l => byId.get(l.id))]));
const tiles = files.map(f => readFileSync(f));
const inputs = [Buffer.from(JSON.stringify({...style, layers})), ...tiles];
const binary = buildBenchmark('worker_vertices', '+simd128', 'internal-testing');
const text = new TextDecoder();
const memory = () => instance.exports.memory.buffer;
const bytes = a => new Uint8Array(a.arrayBuffer, 0, a.length * a.bytesPerElement);
const layout = b => [b.layoutVertexArray, b.layoutVertexArray2, b.indexArray, b.indexArray2].filter(Boolean).map(bytes);
const perLayer = (id, key) => id + '/' + key;
const stages = ['decode', 'select', 'geometry', 'paint', 'total'];
const times = [[], []], allocations = {fresh: {}, reuse: {}};
let rows, output, checking, expected, columns, last, counts, baseline;

function reference() {
    expected = new Map();
    columns = new Map();
    for (const family of families) {
        const features = rows.get(family[0].sourceLayer);
        if (!features?.length) continue;
        const result = build(family, zoom, features);
        if (!result.ranges.length) continue;
        expected.set(family[0].id, result);
        for (const l of family) {
            const {binders} = result.bucket.programConfigurations.get(l.id);
            for (const [key, binder] of Object.entries(binders)) {
                if (properties.has(key) && binder.paintVertexArray) {
                    columns.set(perLayer(l.id, key), bytes(binder.paintVertexArray));
                }
            }
        }
    }
}

const {instance} = await WebAssembly.instantiate(binary, {worker: {
    input_len: i => inputs[i].length,
    read(i, ptr, len) { new Uint8Array(memory(), ptr, len).set(inputs[i]); },
    now: () => performance.now(),
    verify() {
        checking = true;
        counts = {buckets: 0, ranges: 0, vertices: 0, layoutBytes: 0, columns: 0, paintBytes: 0};
    },
    begin(i) {
        last = i === tiles.length - 1;
        const tile = decodeTile(tiles[i]);
        rows = new Map();
        output = [];
        for (const name of names) {
            const layer = tile.layers[name];
            if (layer) rows.set(name, Array.from({length: layer.length}, (_, j) => layer.feature(j)));
        }
        if (checking) reference();
    },
    geometry(i, idPtr, endPtr, len) {
        const id = layers[i].id;
        const family = geometryFamilies.get(id);
        const features = rows.get(layers[i]['source-layer']);
        const ids = new Uint32Array(memory(), idPtr, len);
        const ends = new Uint32Array(memory(), endPtr, len);
        const {bucket} = build(family, zoom, Array.from(ids, j => features[j]), ends);
        output.push(bucket);
        if (checking) {
            const ref = expected.get(id);
            assert(ref, 'Unexpected bucket ' + id);
            assert.deepEqual(Array.from(ids, (j, pos) => [j, ends[pos]]), ref.ranges, id + ' ranges');
            const arrays = layout(bucket);
            assert.deepEqual(arrays, layout(ref.bucket), id + ' geometry');
            expected.delete(id);
            counts.buckets++;
            counts.ranges += len;
            counts.vertices += bucket.layoutVertexArray.length;
            for (const a of arrays) counts.layoutBytes += a.byteLength;
        }
    },
    receive(i, keyPtr, n, ptr, len) {
        // The guest reuses its memory. Keep the owned attribute buffer through the tile.
        const data = new Uint8Array(memory(), ptr, 4 * len).slice();
        output.push(data);
        if (checking) {
            const key = text.decode(new Uint8Array(memory(), keyPtr, n));
            const name = perLayer(layers[i].id, key);
            assert.deepEqual(data, columns.get(name), name);
            columns.delete(name);
            counts.columns++;
            counts.paintBytes += data.byteLength;
        }
    },
    finish() {
        if (checking) {
            assert.deepEqual([...expected.keys()], [], 'Missing buckets');
            assert.deepEqual([...columns.keys()], [], 'Missing paint');
            if (last) {
                assert(counts.buckets > 0);
                if (baseline) assert.deepEqual(counts, baseline);
                baseline = counts;
                checking = false;
            }
        }
        rows = output = null;
    },
    allocated(reuse, stage, calls, bytes) {
        allocations[reuse ? 'reuse' : 'fresh'][stages[stage]] = {calls, bytes};
    },
    sample(reuse, ...ms) { times[reuse].push(ms.map(x => x / files.length)); },
}});
instance.exports.run(files.length, warmup, rounds);
assert(baseline && times.every(run => run.length === rounds));
for (const run of Object.values(allocations)) {
    for (const key of ['calls', 'bytes']) {
        assert.equal(run.total[key], stages.slice(0, -1).reduce((sum, stage) => sum + run[stage][key], 0));
    }
}

function median(values) {
    const sorted = values.toSorted((a, b) => a - b);
    return (sorted[(sorted.length - 1) >> 1] + sorted[sorted.length >> 1]) / 2;
}
const results = stages.map((name, i) => {
    const [fresh, reuse] = times.map(run => run.map(row => row[i]));
    const change = median(reuse.map((v, j) => 100 * (v / fresh[j] - 1)));
    return {name, fresh: median(fresh), reuse: median(reuse), change};
});
console.log(JSON.stringify({tiles: files.length, layers: layers.length, warmup, rounds,
    ...baseline, allocations, msPerTile: results}));
