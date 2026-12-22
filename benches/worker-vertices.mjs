// Compare PaintScan lifetimes or use --pipeline to isolate MVT and geometry costs.
// Run from the repository root with ML_GL_JS_ROOT and ML_STYLE_SPEC.
import {strict as assert} from 'node:assert';
import {readFileSync} from 'node:fs';
import {buildBenchmark} from './support/build.ts';
import {decodeTile, derefLayers, load, requireGL, workerModule} from '../scripts/worker-gl-js.mjs';

const pipeline = process.argv[2] === '--pipeline';
const [styleFile, ...files] = process.argv.slice(pipeline ? 3 : 2);
assert(files.length, 'Usage: node benches/worker-vertices.mjs [--pipeline] STYLE.json Z14.mvt ...');
const {VectorTileFeature} = requireGL('@mapbox/vector-tile');
const {PbfReader} = requireGL('pbf');
const warmup = Number(process.env.WARMUP ?? 4);
const rounds = Number(process.env.ROUNDS ?? 11);
assert(Number.isInteger(warmup) && warmup >= 0 && Number.isInteger(rounds) && rounds > 0);
const source = 'openmaptiles', zoom = 14;
const {build, buildDirect, EvaluationParameters, StyleLayerIndex, properties} = await workerModule({buckets: true});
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
if (pipeline) {
    // The host only sees geometry. The VM still has all tags and IDs for
    // filters, sort keys and supported paint attributes.
    for (const l of geometryLayers) {
        if (l.type !== 'line') continue;
        for (const k of ['line-cap', 'line-join', 'line-miter-limit', 'line-round-limit']) {
            assert(l.layout.get(k).isConstant(), l.id + ' needs feature properties for ' + k);
        }
        assert(l.paint.get('line-dasharray').isConstant(), l.id + ' needs data-driven dashes');
    }
}
const byId = new Map(geometryLayers.map(l => [l.id, l]));
const geometryFamilies = new Map(families.map(f => [f[0].id, f.map(l => byId.get(l.id))]));
const tiles = files.map(f => readFileSync(f));
const inputs = [Buffer.from(JSON.stringify({...style, layers})), ...tiles];
const binary = buildBenchmark('worker_vertices', '+simd128', 'internal-testing');
const text = new TextDecoder();
const memory = () => instance.exports.memory.buffer;
const bytes = a => new Uint8Array(a.arrayBuffer, 0, a.length * a.bytesPerElement);
const layout = b => [b.layoutVertexArray, b.layoutVertexArray2, b.offsetDistanceArray, b.indexArray, b.indexArray2]
    .filter(Boolean).map(bytes);
const perLayer = (id, key) => id + '/' + key;
const stages = ['decode', 'select', 'geometry', 'paint', 'total'];
// Keep these indices in sync with Mode in worker_vertices.rs.
const modes = ['fresh', 'reuse', 'shared', 'direct'];
const variants = pipeline ? modes.slice(1) : modes.slice(0, 2);
const times = Object.fromEntries(variants.map(k => [k, []]));
const allocations = Object.fromEntries(variants.map(k => [k, {}]));
const empty = [];
let rows, pbf, direct, output, checking, expected, columns, last, counts, baseline;
let loads, unique;
let directLoads = pipeline ? 0 : undefined;

// Formatting a full diff of two large vertex buffers can dominate a failed replay.
function checkBytes(actual, expected, name) {
    assert(expected, 'Unexpected buffer ' + name);
    assert.equal(actual.byteLength, expected.byteLength, name + ' byte length');
    if (Buffer.compare(actual, expected) === 0) return;
    const i = actual.findIndex((v, j) => v !== expected[j]);
    assert.fail(name + ' byte ' + i + ' expected ' + expected[i] + ', got ' + actual[i]);
}

function decode(bytes) {
    const tile = decodeTile(bytes);
    const features = new Map();
    for (const name of names) {
        const layer = tile.layers[name];
        if (layer) features.set(name, Array.from({length: layer.length}, (_, j) => layer.feature(j)));
    }
    return features;
}

function reference(rows) {
    expected = new Map();
    columns = new Map();
    if (direct) {
        unique = new Set();
        loads = 0;
    }
    for (const family of families) {
        const features = rows.get(family[0].sourceLayer);
        if (!features?.length) continue;
        const result = build(family, zoom, features);
        if (!result.ranges.length) continue;
        if (direct) for (const [i] of result.ranges) unique.add(features[i]);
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
    begin(i, mode) {
        last = i === tiles.length - 1;
        direct = modes[mode] === 'direct';
        const shared = direct || modes[mode] === 'shared';
        output = [];
        pbf = shared ? new PbfReader(tiles[i]) : null;
        rows = shared ? new Map() : decode(tiles[i]);
        if (checking) reference(shared ? decode(tiles[i]) : rows);
    },
    index(i, extent, ptr, len) {
        // A later memory.grow can detach the guest's buffer. Own the offsets
        // and open just the geometry field when a selected row first appears.
        const spans = new Uint32Array(memory(), ptr, len * 3).slice();
        const cache = new Array(len);
        rows.set(layers[i]['source-layer'], j => {
            if (cache[j]) return cache[j];
            const k = 3 * j;
            pbf.pos = spans[k];
            const feature = new VectorTileFeature(pbf, spans[k + 1], extent, empty, empty);
            feature.type = spans[k + 2];
            cache[j] = feature;
            return feature;
        });
    },
    geometry(i, idPtr, endPtr, len) {
        const id = layers[i].id;
        const family = geometryFamilies.get(id);
        const features = rows.get(layers[i]['source-layer']);
        const ids = new Uint32Array(memory(), idPtr, len);
        const ends = new Uint32Array(memory(), endPtr, len);
        const {bucket, loads: built} = direct ? buildDirect(family, zoom, features, ids, ends) :
            build(family, zoom, Array.from(ids, pbf ? features : j => features[j]), ends);
        output.push(bucket);
        if (checking) {
            if (direct) loads += built;
            const ref = expected.get(id);
            assert(ref, 'Unexpected bucket ' + id);
            assert.equal(len, ref.ranges.length, id + ' ranges');
            for (let j = 0; j < len; j++) {
                const [row, end] = ref.ranges[j];
                if (ids[j] !== row || ends[j] !== end) {
                    assert.deepEqual([ids[j], ends[j]], [row, end], id + ' ranges at ' + j);
                }
            }
            const arrays = layout(bucket);
            const original = layout(ref.bucket);
            assert.equal(arrays.length, original.length, id + ' geometry buffer count');
            arrays.forEach((a, j) => checkBytes(a, original[j], id + ' geometry ' + j));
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
            checkBytes(data, columns.get(name), name);
            columns.delete(name);
            counts.columns++;
            counts.paintBytes += data.byteLength;
        }
    },
    finish() {
        if (checking) {
            assert.deepEqual([...expected.keys()], [], 'Missing buckets');
            assert.deepEqual([...columns.keys()], [], 'Missing paint');
            if (direct) {
                assert.equal(loads, unique.size, 'Expected one geometry load per distinct source row');
                directLoads += loads;
                unique = null;
            }
            if (last) {
                assert(counts.buckets > 0);
                if (baseline) assert.deepEqual(counts, baseline);
                baseline = counts;
                checking = false;
            }
        }
        rows = output = pbf = null;
    },
    allocated(mode, stage, calls, bytes) {
        allocations[modes[mode]][stages[stage]] = {calls, bytes};
    },
    sample(mode, ...ms) { times[modes[mode]].push(ms.map(x => x / files.length)); },
}});
instance.exports.run(files.length, warmup, rounds, pipeline);
assert(baseline && Object.values(times).every(run => run.length === rounds));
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
    const values = variants.map(k => times[k].map(row => row[i]));
    const delta = (a, b) => median(b.map((v, j) => 100 * (v / a[j] - 1)));
    const medians = Object.fromEntries(variants.map((k, j) => [k, median(values[j])]));
    const result = {name, ...medians, change: delta(values[0], values.at(-1))};
    if (pipeline) {
        result.sharedVsReuse = delta(values[0], values[1]);
        result.directVsShared = delta(values[1], values[2]);
    }
    return result;
});
console.log(JSON.stringify({tiles: files.length, layers: layers.length, warmup, rounds,
    ...baseline, directLoads, allocations, msPerTile: results}));
