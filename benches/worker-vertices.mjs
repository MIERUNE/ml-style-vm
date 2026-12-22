// Compare PaintScan lifetimes, MVT and geometry costs, cache lifetimes and buffer delivery.
// Run from the repository root with ML_GL_JS_ROOT and ML_STYLE_SPEC.
import {strict as assert} from 'node:assert';
import {readFileSync} from 'node:fs';
import {workerData} from 'node:worker_threads';
import {buildBenchmark} from './support/build.ts';
import {GeometryPeak} from './support/worker-peak.mjs';
import {PointCache, replayCache} from './support/worker-cache.mjs';
import {DashRuns, dashRequest, replayAtlas} from './support/worker-atlas.mjs';
import {decodeTile, derefLayers, load, requireGL, workerModule} from '../scripts/worker-gl-js.mjs';

const hybrid = process.argv[2] === '--hybrid';
const concurrent = hybrid || process.argv[2] === '--concurrent';
const sender = concurrent && workerData?.task === 'build-tile';
const experiment = concurrent ? 5 : ['--pipeline', '--cache', '--dashes', '--bounded', '--atlas'].indexOf(process.argv[2]) + 1;
const sharedAtlas = experiment === 5;
const bounded = experiment === 4 || sharedAtlas;
const budget = process.env.WORKER_CACHE_POINTS ?? '2048';
const pointBudget = bounded ? Number(budget) : undefined;
if (bounded) assert(budget.trim() && Number.isSafeInteger(pointBudget) && pointBudget >= 0, 'Invalid WORKER_CACHE_POINTS');
const profileHeap = process.env.WORKER_HEAP === '1';
const profilePeak = process.env.WORKER_PEAK === '1';
const profileTransfer = process.env.WORKER_TRANSFER === '1';
if (sharedAtlas) assert((concurrent || !profileHeap) && !profilePeak && !profileTransfer, 'Unsupported atlas diagnostics');
if (profilePeak) assert(experiment >= 2, 'WORKER_PEAK requires --cache, --dashes or --bounded');
if (profileTransfer) assert(experiment === 2, 'WORKER_TRANSFER requires --cache');
if (profilePeak) assert(global.gc, 'WORKER_PEAK=1 requires node --expose-gc');
if (profileHeap) assert(global.gc, 'WORKER_HEAP=1 requires node --expose-gc');
const [styleFile, ...files] = process.argv.slice(experiment ? 3 : 2);
assert(sender || files.length, 'Usage: node benches/worker-vertices.mjs [--pipeline|--cache|--dashes|--bounded|--atlas|--concurrent|--hybrid] STYLE.json Z14.mvt ...');
const {VectorTileFeature} = requireGL('@mapbox/vector-tile');
const {PbfReader} = requireGL('pbf');
const warmup = Number(process.env.WARMUP ?? 4);
const rounds = Number(process.env.ROUNDS ?? (concurrent ? 6 : 11));
assert(Number.isInteger(warmup) && warmup >= 0 && Number.isInteger(rounds) && rounds > 0);
const source = 'openmaptiles', zoom = 14;
const {build, buildDirect, createSharedAtlas, atlasPositions, EvaluationParameters, StyleLayerIndex, properties} =
    await workerModule({buckets: true});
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

// The VM keys a group by the first layer in style order. GL JS groups
// Object.values(layerConfigs), which puts integer-like IDs first. Keep
// that order inside each family for the atlas and paint binders.
const styleOrder = new Map(layers.map((l, i) => [l.id, i]));
const families = new Map(prepare(layers).map(family => {
    const first = family.reduce((a, b) => styleOrder.get(a.id) < styleOrder.get(b.id) ? a : b);
    return [first.id, family];
}));
// The guest performs filtering and stable sorting. Preserve original family
// membership even when removing those two inputs coalesces GL JS layouts.
const geometryLayers = prepare(layers.map(({filter, layout = {}, ...layer}) => ({
    ...layer, layout: Object.fromEntries(Object.entries(layout).filter(([k]) => k !== layer.type + '-sort-key')),
}))).flat();
// A source layer may feed multiple families, including a dashed sibling
// sharing layout with a solid line. The guest also detects clip attributes.
const lineInputs = ['line-cap', 'line-join', 'line-miter-limit', 'line-round-limit'];
const dynamic = new Set(geometryLayers.filter(l => l.type === 'line' &&
    (lineInputs.some(k => !l.layout.get(k).isConstant()) || !l.paint.get('line-dasharray').isConstant()))
    .map(l => l.sourceLayer));
const byId = new Map(geometryLayers.map(l => [l.id, l]));
const geometryFamilies = new Map([...families].map(([id, family]) => [id, family.map(l => byId.get(l.id))]));
const tiles = files.map(f => readFileSync(f === '-' ? 0 : f));
const styleBytes = Buffer.from(JSON.stringify({...style, layers}));
let atlasTile;
const input = i => i ? tiles[atlasTile?.index ?? i - 1] : styleBytes;
const defer = sharedAtlas ? binders => new DashRuns(binders) : undefined;
const binary = sender ? workerData.binary : await WebAssembly.compile(buildBenchmark('worker_vertices', '+simd128', 'internal-testing'));
const text = new TextDecoder();
const memory = () => instance.exports.memory.buffer;
const bytes = a => new Uint8Array(a.arrayBuffer, 0, a.length * a.bytesPerElement);
const layout = b => [b.layoutVertexArray, b.layoutVertexArray2, b.offsetDistanceArray, b.indexArray, b.indexArray2]
    .filter(Boolean).map(bytes);
const dashKeys = ['zoomInPaintVertexArray', 'zoomOutPaintVertexArray'];
const dashBinder = (bucket, layer) => bucket.programConfigurations.get(layer.id).binders['line-dasharray'];
const perLayer = (id, key) => id + '/' + key;
const stages = ['decode', 'select', 'geometry', 'paint', 'total'];
// Keep these indices in sync with Mode in worker_vertices.rs.
const modes = ['fresh', 'reuse', 'shared', 'direct', 'lastUse', 'stream', 'reread', 'firstFit', 'longest'];
const variants = bounded ? ['stream', 'firstFit', 'longest'] : [
    ['fresh', 'reuse'], ['reuse', 'shared', 'direct'], ['reuse', 'direct', 'lastUse'], ['lastUse', 'stream', 'reread'],
][experiment];
const times = Object.fromEntries(variants.map(k => [k, []]));
const allocations = Object.fromEntries(variants.map(k => [k, {}]));
const heap = {};
const peaks = {};
// In the streaming modes even the largest line may live for just one
// iteration. Locate the peak during verification and sample it on replay.
const peakVisits = profilePeak && experiment >= 3 ? Object.fromEntries(variants.map(k => [k, []])) : undefined;
let peakSamples, peak, payloads, payload;
let samples, indexBytes;
const empty = [];
let rows, pbf, direct, output, checking, expected, columns, last, counts, baseline;
let loads, expectedLoads, originalRows;
let directLoads = experiment === 1 || experiment === 2 ? 0 : undefined;
let active, lastUse, cached, pointCache, expectedCache;
const counters = () => Object.fromEntries(variants.map(k => [k, 0]));
const geometryLoads = experiment >= 3 ? counters() : undefined;
const peakCachedRows = experiment >= 3 ? counters() : experiment === 2 ? {direct: 0, lastUse: 0} : undefined;
const pointLoads = bounded ? counters() : undefined;
const peakCachedPoints = bounded ? counters() : undefined;

function snapshot() {
    global.gc();
    return process.memoryUsage().heapUsed;
}

// Formatting a full diff of two large vertex buffers can dominate a failed replay.
function checkBytes(actual, expected, name) {
    assert(expected, 'Unexpected buffer ' + name);
    assert.equal(actual.byteLength, expected.byteLength, name + ' byte length');
    if (Buffer.compare(actual, expected) === 0) return;
    const i = actual.findIndex((v, j) => v !== expected[j]);
    assert.fail(name + ' byte ' + i + ' expected ' + expected[i] + ', got ' + actual[i]);
}

function checkLine(id, family, result, ref) {
    const {bucket} = result;
    const name = family[0].id;
    assert.deepEqual(bucket.lineClipsArray, ref.bucket.lineClipsArray, name + ' line clips');
    assert.equal(bucket.maxLineLength, ref.bucket.maxLineLength, name + ' maximum line length');
    counts.clips += bucket.lineClipsArray.length;
    // Even equal-width patterns can have different pixels. Check the atlas
    // keys and their insertion order in addition to the two position arrays.
    assert.deepEqual(Object.keys(result.dashDependencies), Object.keys(ref.dashDependencies), name + ' dashes');
    if (atlasTile && result.runs) {
        assert.deepEqual(result.dashDependencies, ref.dashDependencies, name + ' dash values');
        atlasTile.buckets.set(id, {result, ref});
        return;
    }
    if (ref.atlas || result.atlas) {
        assert.equal(result.atlas?.nextRow, ref.atlas?.nextRow, name + ' atlas rows');
        checkBytes(result.atlas.data, ref.atlas.data, name + ' atlas pixels');
    }
    checkDashes(family, bucket, ref.bucket);
}

function checkDashes(family, bucket, reference) {
    for (const l of family) {
        const binder = dashBinder(bucket, l);
        const expected = dashBinder(reference, l);
        for (const key of dashKeys) {
            if (!expected?.[key] && !binder?.[key]) continue;
            assert.equal(binder?.[key]?.length, bucket.layoutVertexArray.length, l.id + ' ' + key);
            const data = bytes(binder[key]);
            checkBytes(data, bytes(expected[key]), l.id + ' ' + key);
            counts.dashBytes += data.byteLength;
        }
    }
}

function attributes(dict, n, numbers, count, tags, words, len) {
    const [keys, values] = JSON.parse(text.decode(new Uint8Array(memory(), dict, n)));
    const floats = new Float64Array(memory(), numbers, count);
    let cursor = 0;
    for (let i = 0; i < values.length; i++) if (values[i] === null) values[i] = floats[cursor++];
    assert.equal(cursor + len, count);
    const ids = floats.slice(cursor);
    const indices = new Uint32Array(memory(), tags, words).slice();
    return (feature, j) => {
        if (!Number.isNaN(ids[j])) feature.id = ids[j];
        for (let i = indices[j]; i < indices[j + 1]; i += 2) {
            feature.properties[keys[indices[i]]] = values[indices[i + 1]];
        }
    };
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
    for (const [id, family] of families) {
        const features = rows.get(family[0].sourceLayer);
        if (!features?.length) continue;
        const result = build(family, zoom, features, undefined, atlasTile);
        if (!result.ranges.length) continue;
        expected.set(id, result);
        for (const l of family) {
            const {binders} = result.bucket.programConfigurations.get(l.id);
            for (const [key, binder] of Object.entries(binders)) {
                if (properties.has(key) && binder.paintVertexArray) {
                    columns.set(perLayer(l.id, key), bytes(binder.paintVertexArray));
                }
            }
        }
    }
    if (!direct) return;
    // Replay the independent GL JS ranges in guest bucket order. A row
    // survives until the next hit unless a dashed bucket discards it.
    const resident = new Set();
    const visits = bounded ? [] : undefined;
    loads = expectedLoads = 0;
    for (const layer of layers) {
        const ref = expected.get(layer.id);
        if (!ref) continue;
        const features = rows.get(layer['source-layer']);
        for (const [i] of ref.ranges) {
            const row = features[i];
            if (bounded) {
                visits.push(row);
                continue;
            }
            if (!resident.has(row)) expectedLoads++;
            if (active === 'reread' && ref.atlas) resident.delete(row);
            else resident.add(row);
        }
    }
    if (bounded) {
        expectedCache = replayCache(visits, active, pointBudget);
        expectedLoads = expectedCache.loads;
    }
}

function verifyCache(stats) {
    const retained = pointCache?.peakPoints ?? peak.streamPeak;
    assert.deepEqual({loads, pointLoads: peak.loadedPoints, peakCachedPoints: retained, peakPoints: stats.points},
        expectedCache, active + ' geometry replay');
    pointLoads[active] += peak.loadedPoints;
    peakCachedPoints[active] = Math.max(peakCachedPoints[active], retained);
    if (!pointCache) return;
    assert(retained <= pointBudget);
    assert.equal(pointCache.points, 0);
    assert.equal(pointCache.rows, 0);
    peakCachedRows[active] = Math.max(peakCachedRows[active], pointCache.peakRows);
}

const instance = await WebAssembly.instantiate(binary, {worker: {
    input_len: i => input(i).length,
    read(i, ptr, len) { new Uint8Array(memory(), ptr, len).set(input(i)); },
    now: () => performance.now(),
    needs_attributes: i => dynamic.has(layers[i]['source-layer']),
    begin_heap_pass(mode) {
        const name = modes[mode];
        if (profileHeap) heap[name] = [];
        if (profilePeak && name !== 'reuse') peaks[name] = [];
        samples = heap[name];
        peakSamples = peaks[name];
        return Boolean(samples || peakSamples);
    },
    begin_transfer_pass() {
        if (!profileTransfer) return false;
        samples = peakSamples = undefined;
        payloads = [];
        return true;
    },
    verify() {
        // Only the parent runs the independent GL JS oracle. Its buffers
        // stay out of the builder workers' heap and capacity measurements.
        if (sender) return;
        checking = true;
        if (atlasTile?.index) return;
        counts = {buckets: 0, ranges: 0, vertices: 0, layoutBytes: 0, columns: 0, paintBytes: 0, clips: 0, dashBytes: 0};
    },
    begin(i, mode) {
        if (atlasTile) i = atlasTile.index;
        active = modes[mode];
        if (checking && (peakVisits || bounded)) peak = new GeometryPeak(() => 0);
        if (peakSamples) peak = new GeometryPeak(snapshot, peakVisits?.[active][i]);
        if (bounded && active !== 'stream') pointCache = new PointCache(pointBudget, active === 'longest', peak);
        if (payloads) payload = [];
        last = i === tiles.length - 1;
        lastUse = bounded || active === 'lastUse' || active === 'stream' || active === 'reread';
        direct = lastUse || active === 'direct';
        cached = indexBytes = 0;
        const shared = direct || active === 'shared';
        output = [];
        pbf = shared ? new PbfReader(tiles[i]) : null;
        rows = shared ? new Map() : decode(tiles[i]);
        if (checking) {
            originalRows = shared ? decode(tiles[i]) : rows;
            reference(originalRows);
        }
    },
    index(i, extent, ptr, len, dict, n, numbers, count, tags, words) {
        // A later memory.grow can detach the guest's buffer. Own the offsets
        // and open just the geometry field when a selected row first appears.
        const spans = new Uint32Array(memory(), ptr, len * 3).slice();
        const name = layers[i]['source-layer'];
        const attach = n && attributes(dict, n, numbers, count, tags, words, len);
        // Count the exact copies retained on the JS side. V8 accounts for
        // freed backing stores asynchronously across garbage collections.
        if (samples) indexBytes += spans.byteLength + (n ? len * 8 + words * 4 : 0);
        function read(j) {
            const k = 3 * j;
            pbf.pos = spans[k];
            const feature = new VectorTileFeature(pbf, spans[k + 1], extent, empty, empty);
            feature.type = spans[k + 2];
            if (attach) {
                attach(feature, j);
                if (checking) {
                    const original = originalRows.get(name)[j];
                    assert.equal(feature.id, original.id, name + ' feature ID');
                    assert.deepEqual(feature.properties, original.properties, name + ' properties');
                }
            }
            return feature;
        }
        if (pointCache) {
            rows.set(name, pointCache.layer(len, read));
            return;
        }
        const cache = new Array(len);
        rows.set(name, (j, final) => {
            const keep = !lastUse || !final;
            if (cache[j]) {
                const feature = cache[j];
                if (!keep) {
                    cache[j] = undefined;
                    if (checking) cached--;
                }
                return feature;
            }
            const feature = read(j);
            if (keep) {
                cache[j] = feature;
                if (checking && peakCachedRows) {
                    peakCachedRows[active] = Math.max(peakCachedRows[active], ++cached);
                }
            }
            return feature;
        });
    },
    geometry(i, idPtr, endPtr, len) {
        const id = layers[i].id;
        const family = geometryFamilies.get(id);
        const features = rows.get(layers[i]['source-layer']);
        const ids = new Uint32Array(memory(), idPtr, len);
        const ends = new Uint32Array(memory(), endPtr, len);
        const result = direct ? buildDirect(family, zoom, features, ids, ends, peak, active, defer) :
            build(family, zoom, Array.from(ids, pbf ? features : j => features[j]), ends);
        const {bucket, loads: built} = result;
        output.push(bucket);
        if (sender) {
            atlasTile.buffers.push(...layout(bucket));
            if (result.runs) atlasTile.buckets.set(id, {result});
        }
        if (payload) {
            payload.push(...layout(bucket));
            for (const layer of family) {
                const binder = dashBinder(bucket, layer);
                for (const key of dashKeys) if (binder?.[key]) payload.push(bytes(binder[key]));
            }
        }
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
            if (atlasTile) atlasTile.buffers.push(...arrays);
            const original = layout(ref.bucket);
            assert.equal(arrays.length, original.length, id + ' geometry buffer count');
            arrays.forEach((a, j) => checkBytes(a, original[j], id + ' geometry ' + j));
            if (family[0].type === 'line') checkLine(id, family, result, ref);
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
        if (atlasTile) atlasTile.buffers.push(data);
        if (payload) payload.push(data);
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
        if (peak) {
            const stats = peak.finish(lastUse);
            if (checking) {
                peakVisits?.[active].push(peak.peakVisit);
                if (bounded) verifyCache(stats);
                if (atlasTile) {
                    assert.equal(stats.pendingPoints, 0);
                    assert.equal(stats.pendingRows, 0);
                    peaks[active] = Math.max(peaks[active] ?? 0, stats.points);
                }
            } else {
                if (peakVisits) assert.equal(peak.peakVisit, peak.sampleVisit, 'Peak visit changed on replay');
                peakSamples.push(stats);
            }
            peak = undefined;
        }
        if (payload) {
            // Copy just the used bytes. GL JS backing stores can include spare capacity.
            payloads.push(payload.filter(v => v.byteLength).map(v => v.slice().buffer));
            payload = undefined;
        }
        if (checking) {
            assert.deepEqual([...expected.keys()], [], 'Missing buckets');
            assert.deepEqual([...columns.keys()], [], 'Missing paint');
            if (direct) {
                assert.equal(loads, expectedLoads, active + ' geometry loads');
                if (!lastUse) directLoads += loads;
                if (geometryLoads) geometryLoads[active] += loads;
                if (peakCachedRows) assert.equal(cached, lastUse ? 0 : expectedLoads, 'Live rows at tile end');
            }
            if (last && !atlasTile) finishVerification();
        }
        if (samples) {
            // Hold the delivered buffers and release just the tile's JS input.
            const before = snapshot();
            rows = pbf = null;
            samples.push({heapUsed: before - snapshot(), indexBytes});
        }
        rows = output = pbf = originalRows = pointCache = null;
    },
    allocated(mode, stage, calls, bytes) {
        allocations[modes[mode]][stages[stage]] = {calls, bytes};
    },
    sample(mode, ...ms) { times[modes[mode]].push(ms.map(x => x / files.length)); },
}});
function finishVerification() {
    assert(counts.buckets > 0);
    if (baseline) assert.deepEqual(counts, baseline);
    baseline = counts;
    checking = false;
}

function buildTile(tile, variant) {
    atlasTile = tile;
    instance.exports.run(1, 0, 0, 5, variant);
    assert.equal(active, variants[variant]);
    atlasTile = undefined;
}

function paintTile(tile, positions) {
    for (const [id, {result, ref}] of tile.buckets) {
        result.runs.paint(positions);
        const family = families.get(id);
        if (ref) checkDashes(family, result.bucket, ref.bucket);
        for (const layer of family) {
            const binder = dashBinder(result.bucket, layer);
            for (const key of dashKeys) if (binder?.[key]) tile.buffers.push(bytes(binder[key]));
        }
    }
    return tile.buffers.filter(view => view.byteLength);
}

if (concurrent) {
    const {measureConcurrent, serveTiles} = await import('./support/worker-concurrent.mjs');
    const variant = variants.indexOf('firstFit');
    if (sender) {
        serveTiles(input => {
            tiles[0] = input;
            const tile = {index: 0, buckets: new Map(), buffers: []};
            buildTile(tile, variant);
            tiles.length = 0;
            return {tile, request: dashRequest(tile, families), wasm: memory().byteLength};
        }, paintTile, profileHeap);
    } else {
        const atlas = createSharedAtlas(), referenceAtlas = createSharedAtlas();
        const limit = Number(process.env.WORKER_IN_FLIGHT ?? 4);
        const threshold = process.env.WORKER_SPARE_PERCENT ?? '50';
        if (hybrid) assert(threshold.trim(), 'Invalid WORKER_SPARE_PERCENT');
        const delivery = await measureConcurrent({
            script: new URL(import.meta.url), binary, styleFile, tiles, limit, rounds, profileHeap,
            sparePercent: hybrid ? Number(threshold) : undefined,
            resolve: dependencies => atlasPositions(dependencies, atlas),
            reference(index) {
                const tile = {index, buckets: new Map(), buffers: [], positions: {}, atlas: referenceAtlas,
                    pendingRows: 0, pendingPoints: 0};
                buildTile(tile, variant);
                return {positions: tile.positions, buffers: paintTile(tile, tile.positions)};
            },
        });
        finishVerification();
        assert.equal(atlas.nextRow, referenceAtlas.nextRow);
        checkBytes(atlas.data, referenceAtlas.data, 'Concurrent atlas pixels');
        assert.equal(delivery.bytes, baseline.layoutBytes + baseline.paintBytes + baseline.dashBytes);
        console.log(JSON.stringify({tiles: tiles.length, ...baseline, pointBudget, mode: active,
            geometryLoads: geometryLoads[active], pointLoads: pointLoads[active], delivery}));
    }
} else if (sharedAtlas) {
    let atlas;
    for (const variant of variants.keys()) {
        const result = await replayAtlas(createSharedAtlas(), families, tiles.length,
            tile => buildTile(tile, variant), checkDashes);
        finishVerification();
        if (atlas) assert.deepEqual(result, atlas);
        atlas = result;
    }
    console.log(JSON.stringify({tiles: tiles.length, layers: layers.length, ...baseline, pointBudget,
        geometryLoads, pointLoads, peakCachedRows, peakCachedPoints, peakLivePoints: peaks, atlas}));
} else {
    instance.exports.run(files.length, warmup, rounds, experiment, 0);
    assert(baseline && Object.values(times).every(run => run.length === rounds));
    for (const run of Object.values(allocations)) {
        for (const key of ['calls', 'bytes']) {
            assert.equal(run.total[key], stages.slice(0, -1).reduce((sum, stage) => sum + run[stage][key], 0));
        }
    }

    const ordered = values => values.toSorted((a, b) => a - b);
    function midpoint(sorted) {
        return (sorted[(sorted.length - 1) >> 1] + sorted[sorted.length >> 1]) / 2;
    }
    const median = values => midpoint(ordered(values));
    function distribution(values) {
        const sorted = ordered(values);
        return {median: midpoint(sorted), p95: sorted[Math.ceil(0.95 * sorted.length) - 1], max: sorted.at(-1)};
    }
    function summarize(samples) {
        assert.equal(samples.length, files.length);
        return Object.fromEntries(Object.keys(samples[0]).map(key => [key, distribution(samples.map(s => s[key]))]));
    }
    const summaries = groups => Object.fromEntries(Object.entries(groups).map(([k, rows]) => [k, summarize(rows)]));
    let workerTransfer;
    if (payloads) {
        assert.equal(payloads.length, files.length);
        const {measureTransfer} = await import('./support/worker-transfer.mjs');
        const {cloneMs, transferMs, ...totals} = await measureTransfer(payloads, rounds);
        workerTransfer = {...totals, cloneMs: distribution(cloneMs), transferMs: distribution(transferMs)};
        assert.equal(workerTransfer.bytes, baseline.layoutBytes + baseline.paintBytes + baseline.dashBytes);
    }
    const results = stages.map((name, i) => {
        const values = variants.map(k => times[k].map(row => row[i]));
        const delta = (a, b) => median(b.map((v, j) => 100 * (v / a[j] - 1)));
        const medians = Object.fromEntries(variants.map((k, j) => [k, median(values[j])]));
        const result = {name, ...medians, change: delta(values[0], values.at(-1))};
        if (experiment === 1) {
            result.sharedVsReuse = delta(values[0], values[1]);
            result.directVsShared = delta(values[1], values[2]);
        } else if (experiment === 2) {
            result.directVsReuse = delta(values[0], values[1]);
            result.lastUseVsDirect = delta(values[1], values[2]);
        } else if (experiment === 3) {
            result.streamVsLastUse = delta(values[0], values[1]);
            result.rereadVsStream = delta(values[1], values[2]);
        } else if (bounded) {
            result.firstFitVsStream = delta(values[0], values[1]);
            result.longestVsFirstFit = delta(values[1], values[2]);
        }
        return result;
    });
    console.log(JSON.stringify({tiles: files.length, layers: layers.length, warmup, rounds,
        ...baseline, directLoads, geometryLoads, peakCachedRows, pointBudget, peakCachedPoints, pointLoads,
        allocations, msPerTile: results,
        retainedInputBytes: profileHeap ? summaries(heap) : undefined,
        geometryPeak: profilePeak ? summaries(peaks) : undefined, workerTransfer}));
}
