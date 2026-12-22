import {strict as assert} from 'node:assert';
import {execFileSync} from 'node:child_process';
import {test} from 'node:test';
import {GeometryPeak} from '../benches/support/worker-peak.mjs';
import {DashRuns, replayAtlas} from '../benches/support/worker-atlas.mjs';
import {PointCache, replayCache} from '../benches/support/worker-cache.mjs';
import {measureTransfer} from '../benches/support/worker-transfer.mjs';
import {hybridPacket, measureConcurrent, recordBatch} from '../benches/support/worker-concurrent.mjs';

const live = process.env.ML_GL_JS_ROOT && process.env.ML_STYLE_SPEC;

test('hybrid transfer crops a shared store once and preserves overlaps and gaps', () => {
    const source = Uint8Array.from({length: 12}, (_, i) => i);
    const left = source.subarray(2, 5), right = source.subarray(3, 6), tail = source.subarray(7, 8);
    const dense = Uint8Array.of(10, 20, 30, 40).subarray(0, 3);
    const views = [tail, dense, left, right];
    const packet = hybridPacket(views, 50);
    assert.deepEqual(packet, views);
    assert.equal(packet[1], dense);
    // The enclosing span is [2, 8), exactly half the original capacity.
    assert.equal(packet[0].buffer.byteLength, 6);
    assert.notEqual(packet[0].buffer, source.buffer);
    assert.equal(packet[0].buffer, packet[2].buffer);
    assert.equal(packet[2].buffer, packet[3].buffer);
    assert.equal(packet[0].byteOffset, 5);
    packet[2][1] = 99;
    assert.equal(packet[3][0], 99);
    assert.equal(source[3], 3);
    for (const [i, view] of hybridPacket(views, 51).entries()) assert.equal(view, views[i]);
    assert.equal(hybridPacket([source], 0)[0], source);
    assert.equal(hybridPacket([left], 100)[0], left);
    assert.deepEqual(hybridPacket([], 50), []);
});

test('hybrid acknowledgements restore only moved stores across all six orders', async () => {
    const script = new URL('data:text/javascript,' + encodeURIComponent(`
        import {serveTiles} from '${import.meta.resolve('../benches/support/worker-concurrent.mjs')}';
        serveTiles(input => ({
            tile: {buffers: [input.subarray(2, 5), input.slice(7), input.subarray(3, 6)]},
            request: {dependencies: {}, bytes: 0}, wasm: 64,
        }), tile => tile.buffers, false);
    `));
    const input = Uint8Array.from({length: 12}, (_, i) => i);
    const options = {
        script, styleFile: 'fixture', tiles: [input], rounds: 6, limit: 1, resolve: () => ({}),
        reference: () => ({positions: {}, buffers: [input.subarray(2, 5), input.slice(7), input.subarray(3, 6)]}),
    };
    const result = await measureConcurrent({...options, sparePercent: 50});
    assert.equal(result.bytes, 11);
    assert.equal(result.directBytes, 17);
    assert.deepEqual(result.hybrid, {sparePercent: 50, stores: 2, copiedStores: 1, copiedBytes: 4, bytes: 9});
    assert.equal(result.peakBytes.hybridBuffers, 21);
    assert.equal(result.peakBytes.hybridReceived, 9);
    assert.equal(result.peakBytes.cloneBuffers, undefined);
    for (const key of ['transfer', 'direct', 'hybrid']) {
        assert.equal(result.ms[key + 'Cost'].samples, 6);
        assert(result.ms[key + 'Cost'].median >= result.ms[key].median);
    }
    for (const sparePercent of [-1, 101, 0.1, NaN]) {
        await assert.rejects(measureConcurrent({...options, sparePercent}), /WORKER_SPARE_PERCENT/);
    }
});

test('batch peaks use simultaneous bytes and keep heap changes separate from backing stores', () => {
    const peaks = {};
    const row = (used, capacity, heap) => ({used, capacity, heap, runBytes: 16});
    const first = [row(4, 40, -5), row(6, 60, 15)];
    const second = [row(50, 50, 8)];
    assert.equal(recordBatch(peaks, first, first, true), 10);
    assert.equal(recordBatch(peaks, second, second, true), 50);
    assert.deepEqual(peaks, {
        waitingUsed: 50, waitingCapacity: 100, waitingRuns: 32, waitingHeapDelta: 10,
        readyUsed: 50, readyCapacity: 100, readyHeapDelta: 10, transferBuffers: 110, cloneBuffers: 150,
    });
    const mixed = {};
    const packed = first.map(row => ({...row, hybrid: {bytes: row.used, copiedBytes: row.used}}));
    const direct = [{...second[0], hybrid: {bytes: 50, copiedBytes: 0}}];
    recordBatch(mixed, first, packed, false);
    recordBatch(mixed, second, direct, false);
    assert.equal(mixed.hybridBuffers, 110);
    assert.equal(mixed.hybridReceived, 50);
});

test('concurrent delivery counts shared stores once and includes the final partial batch', async () => {
    // Two views share one backing store. The empty tile must still reply.
    const script = new URL('data:text/javascript,' + encodeURIComponent(`
        import {serveTiles} from '${import.meta.resolve('../benches/support/worker-concurrent.mjs')}';
        serveTiles(input => ({
            tile: {buffers: input.length ? [input.subarray(0, 1), input.subarray(2)] : []},
            request: {dependencies: {}, bytes: 0}, wasm: 64,
        }), tile => tile.buffers, false);
    `));
    const tiles = [Uint8Array.of(3, 0, 4), Uint8Array.of(7, 0, 8, 9), new Uint8Array()];
    const options = {
        script, tiles, styleFile: 'fixture', rounds: 2, limit: 2, resolve: () => ({}),
        reference(i) {
            const view = tiles[i];
            return {positions: {}, buffers: view.length ? [view.slice(0, 1), view.slice(2)] : []};
        },
    };
    const result = await measureConcurrent(options);
    assert.equal(result.workers, 2);
    assert.equal(result.batches, 2);
    assert.equal(result.requests, 0);
    assert.equal(result.buffers, 4);
    assert.equal(result.bytes, 5);
    assert.equal(result.directBytes, 7);
    assert.deepEqual(result.peakBytes, {
        waitingUsed: 5, waitingCapacity: 7, waitingRuns: 0, readyUsed: 5, readyCapacity: 7,
        transferBuffers: 12, cloneBuffers: 17, wasm: 128,
    });
    for (const key of ['clone', 'transfer', 'direct']) {
        assert.equal(result.ms[key + 'Prep'].samples, 6);
        assert.equal(result.ms[key].samples, 6);
        assert.equal(result.ms[key + 'Batch'].samples, 2);
        assert(result.ms[key].p95 >= result.ms[key].median);
    }
    // The reference owns compact slices. The workers share a store with an
    // internal gap per nonempty tile, which even a zero threshold preserves.
    const mixed = await measureConcurrent({...options, sparePercent: 0});
    assert.deepEqual(mixed.hybrid, {sparePercent: 0, stores: 2, copiedStores: 0, copiedBytes: 0, bytes: 7});
    assert.equal(mixed.ms.hybridCost.samples, 6);
    assert.equal(mixed.ms.hybridBatch.samples, 2);
    for (const limit of [0, -1, 0.5, Infinity]) {
        await assert.rejects(measureConcurrent({...options, limit}), /WORKER_IN_FLIGHT/);
    }
    await assert.rejects(measureConcurrent({...options, reference: i => {
        const result = options.reference(i);
        if (!i) result.buffers.reverse();
        return result;
    }}), /Tile buffer/);
});

test('deferred dashes coalesce adjacent ranges independently for each binder', () => {
    const calls = [];
    const binders = ['a', 'b'].map(layerId => ({
        layerId, zoomInPaintVertexArray: [], zoomOutPaintVertexArray: [],
        populatePaintArray(end, feature, {dashPositions}) {
            const {min, mid, max} = feature.dashes[layerId];
            calls.push([layerId, end, dashPositions[min], dashPositions[mid], dashPositions[max]]);
        },
    }));
    const runs = new DashRuns(binders);
    const pattern = (min, mid, max) => ({min, mid, max});
    const one = pattern('a', 'b', 'c'), two = pattern('a', 'b', 'd');
    runs.append(3, {a: one, b: two});
    runs.append(3, {a: two, b: one}); // No vertices. The atlas still receives the dependency.
    runs.append(9, {a: one, b: one});
    runs.append(13, {a: two, b: one});
    runs.append(15, {a: one, b: one});
    runs.seal();
    one.mid = 'changed';
    assert.equal(runs.ranges, 8);
    assert.equal(runs.bytes, 5 * 16);
    assert.deepEqual(calls, []);
    assert.throws(() => runs.paint({a: 1, b: 2, c: 3}), /Missing dash position d/);
    assert.deepEqual(calls, []);
    runs.paint({a: 1, b: 2, c: 3, d: 4});
    assert.deepEqual(calls, [
        ['a', 9, 1, 2, 3], ['a', 13, 1, 2, 4], ['a', 15, 1, 2, 3],
        ['b', 3, 1, 2, 4], ['b', 15, 1, 2, 3],
    ]);
});

test('one point budget covers all layers and admits longer multipart rows atomically', () => {
    const cache = new PointCache(10, true);
    const a = cache.layer(4, () => ({}));
    const b = cache.layer(4, () => ({}));
    const add = (lookup, index, ...sizes) => {
        const feature = lookup(index, false);
        feature.geometry = sizes.map(n => new Array(n));
        lookup.retain(index, feature);
        return feature;
    };
    const short = add(a, 0, 2);
    const large = add(b, 0, 6);
    const later = add(a, 1, 2);
    // A five-point row cannot displace the six-point row. Keep both short rows too.
    add(a, 2, 5);
    add(b, 1, 11);
    assert.equal(cache.points, 10);
    assert.equal(a(0, false), short);
    assert.equal(a(1, false), later);
    assert.equal(b(0, false), large);
    const longer = add(b, 2, 2, 2);
    assert.notEqual(a(0, false), short);
    assert.notEqual(a(1, false), later);
    assert.equal(b(2, true), longer);
    assert.equal(b(0, true), large);
    assert.equal(cache.rows, 0);
    assert.equal(cache.points, 0);
    assert.equal(cache.peakPoints, 10);
});

test('equal costs keep older rows and a final hit frees space', () => {
    const cache = new PointCache(7, true);
    const layer = cache.layer(4, () => ({geometry: [new Array(3)]}));
    const first = layer(0, false), second = layer(1, false);
    layer.retain(0, first);
    layer.retain(1, second);
    layer.retain(2, {geometry: [new Array(4)]});
    assert.notEqual(layer(1, false), second);
    assert.equal(layer(0, true), first);
    const next = layer(3, false);
    layer.retain(3, next);
    assert.equal(layer(3, true), next);
    assert.equal(cache.points, 4);
    for (const invalid of [-1, 1.2, NaN, Infinity]) assert.throws(() => new PointCache(invalid, true));
});

test('bounded caches agree with independent replay over repeated visits across layers', () => {
    const rows = [0, 3, 5, 3, 1, 4, 9, 2].map((n, i) => ({
        layer: i % 2, index: i >> 1, loadGeometry: () => [new Array(n)],
    }));
    const visits = [0, 1, 2, 3, 4, 5, 6, 1, 0, 2, 4, 3, 7, 5, 6, 0, 3, 1, 4, 2].map(i => rows[i]);
    for (const mode of ['firstFit', 'longest']) {
        for (let limit = 0; limit <= 27; limit++) {
            const peak = new GeometryPeak(() => 0);
            const cache = new PointCache(limit, mode === 'longest', peak);
            const layers = [0, 1].map(() => cache.layer(4, () => ({})));
            let loads = 0;
            for (const [i, row] of visits.entries()) {
                const final = i === visits.lastIndexOf(row);
                const lookup = layers[row.layer];
                const feature = lookup(row.index, final);
                const fresh = !feature.geometry;
                if (fresh) {
                    feature.geometry = row.loadGeometry();
                    loads++;
                }
                peak.load(feature.geometry, fresh, final, false);
                if (fresh && !final) lookup.retain(row.index, feature);
                assert(cache.points <= limit);
                assert.equal(peak.points, cache.points);
                assert.equal(peak.rows, cache.rows);
            }
            const peakPoints = peak.finish(true).points;
            assert.deepEqual({loads, pointLoads: peak.loadedPoints, peakCachedPoints: cache.peakPoints, peakPoints},
                replayCache(visits, mode, limit));
        }
    }
    assert.equal(replayCache(visits, 'stream', 0).loads, rows.length);
});

test('single-use geometry counts while active even with an empty cache', () => {
    function visit(peak) {
        for (const n of [2, 7]) {
            peak.load([new Array(n)], true, true, false);
            peak.endBucket();
        }
    }
    const first = new GeometryPeak(() => 0);
    visit(first);
    assert.equal(first.peakVisit, 2);
    const snapshots = [100, 115, 140, 110];
    const peak = new GeometryPeak(() => snapshots.shift(), first.peakVisit);
    visit(peak);
    assert.deepEqual(peak.finish(true), {rows: 1, points: 7, pendingRows: 0, pendingPoints: 0, heapUsed: 40});
});

test('pending geometry survives eviction without double-counting cached coordinates', () => {
    const peak = new GeometryPeak(() => 0);
    const line = [new Array(3)], multipart = [new Array(2), new Array(4)];
    peak.load(line, true, false, false);
    peak.endBucket();
    // This bucket evicts both a cached row and a single-use row before drawing either.
    peak.load(line, false, true, true);
    peak.load(multipart, true, true, true);
    peak.endBucket();
    peak.load(line, true, true, false);
    peak.endBucket();
    assert.deepEqual(peak.finish(true), {rows: 2, points: 9, pendingRows: 2, pendingPoints: 9, heapUsed: 0});
});

test('Worker delivers every buffer in order and handles sparse tiles', async () => {
    const bytes = Uint8Array.of(0, 255, 7);
    const result = await measureTransfer([[], [bytes.buffer, Uint8Array.of(8, 9).buffer]], 2);
    assert.equal(result.buffers, 2);
    assert.equal(result.bytes, 5);
    assert.equal(result.samplesPerMethod, 4);
    assert.deepEqual([...bytes], [0, 255, 7]);
    for (const values of [result.cloneMs, result.transferMs]) {
        assert.equal(values.length, 4);
        assert(values.every(ms => Number.isFinite(ms) && ms >= 0));
    }
});

const skip = !live && 'Set ML_GL_JS_ROOT and ML_STYLE_SPEC to run the Wasm worker fixture';
const line = (id, tags, geometry) => ({id, type: 2, tags, geometry});

test('atlas requests follow GL JS family order and reuse positions across sparse tiles', {skip}, async () => {
    const {workerModule} = await import('./worker-gl-js.mjs');
    const {createSharedAtlas} = await workerModule({buckets: true});
    const atlas = createSharedAtlas();
    const families = new Map([['left', 1], ['right', 2]]);
    const replies = [];
    const stats = await replayAtlas(atlas, families, 3, tile => {
        if (tile.index === 1) return;
        const left = tile.index ? [3, 1] : [1, 3];
        const right = [2, 2];
        tile.positions.left = atlas.getDash(left, false);
        tile.positions.right = atlas.getDash(right, false);
        // The VM can visit the families in the opposite order. The first
        // tile's right entry must survive when the left pattern changes.
        for (const [id, dasharray] of [['right', right], ['left', left]]) {
            const runs = {ranges: 0, bytes: 0, paint: positions => replies.push(positions[id].y)};
            const dashDependencies = {[id]: {dasharray, round: false}};
            tile.buckets.set(id, {result: {runs, dashDependencies}, ref: {}});
        }
    }, () => {});
    assert.deepEqual(replies, [1, 0, 1, 2]);
    assert.equal(stats.requests, 2);
    assert.equal(stats.requestedKeys, 4);
    assert.equal(stats.patterns, 3);
});

function run(input, mode, style = 'worker-lines', limit = 4) {
    const profile = mode === '--cache' ? '1' : '0';
    return JSON.parse(execFileSync(process.execPath, [
        '--expose-gc', 'benches/worker-vertices.mjs', ...(mode ? [mode] : []), `tests/compatibility/${style}.json`, '-',
    ], {
        input, encoding: 'utf8',
        env: {...process.env, WARMUP: '0', ROUNDS: '1',
            WORKER_HEAP: ['--concurrent', '--hybrid'].includes(mode) ? '1' : profile, WORKER_IN_FLIGHT: '2',
            WORKER_SPARE_PERCENT: '50',
            WORKER_PEAK: ['--dashes', '--bounded'].includes(mode) ? '1' : profile,
            WORKER_TRANSFER: profile, WORKER_CACHE_POINTS: String(limit)},
    }));
}

test('shared MVT inputs preserve dynamic lines, both dash buffers and clipped distances', {skip}, async () => {
    const {requireGL} = await import('./worker-gl-js.mjs');
    const {fromGeojsonVt} = requireGL('@maplibre/vt-pbf');
    // Repeated IDs, zero and a missing ID must still refer to distinct rows.
    // Only the waterway layer has clip keys. Its layout and paint are fixed.
    const tile = fromGeojsonVt({
        transportation: {features: [
            line(7, {rank: 3, class: 'primary'}, [[[3, 5], [30, 50], [70, 10]]]),
            line(0, {rank: 1, class: 'minor'}, [[[0, 0], [90, 20], [70, 70]]]),
            line(7, {rank: 1, bridge: true}, [[[0, 20], [64, 20]], [[50, 50], [20, 80]]]),
            line(undefined, {class: 'primary'}, [[[2, 2], [40, 100], [4, 8]]]),
            {id: 9, type: 1, tags: {class: 'primary'}, geometry: [[44, 66]]},
        ]},
        waterway: {features: [
            line(7, {geojsonvt_clip_start: 0.25, geojsonvt_clip_end: 0.75}, [[[0, 0], [30, 40], [30, 120]]]),
            line(0, {geojsonvt_clip_start: 0}, [[[0, 0], [50, 90]]]),
        ]},
    }, {extent: 2048, version: 2});
    const pipeline = run(tile, '--pipeline');
    const cache = run(tile, '--cache');
    assert.equal(pipeline.directLoads, 6);
    assert.equal(cache.directLoads, 6);
    assert.deepEqual(cache.peakCachedRows, {direct: 6, lastUse: 4});
    assert.equal(pipeline.geometryPeak, undefined);
    assert.equal(pipeline.workerTransfer, undefined);
    const {direct, lastUse} = cache.geometryPeak;
    assert.equal(direct.rows.max, 6);
    assert.equal(direct.points.max, 18);
    assert.equal(lastUse.rows.max, 4);
    assert.equal(lastUse.points.max, 13);
    for (const mode of [direct, lastUse]) {
        assert.equal(mode.pendingRows.max, 4);
        assert.equal(mode.pendingPoints.max, 13);
        assert(Number.isFinite(mode.heapUsed.max));
    }
    assert.equal(cache.workerTransfer.bytes, 5056);
    assert.equal(cache.workerTransfer.samplesPerMethod, 1);
    const dashes = run(tile, '--dashes');
    assert.deepEqual(dashes.geometryLoads, {lastUse: 6, stream: 6, reread: 10});
    assert.deepEqual(dashes.peakCachedRows, {lastUse: 4, stream: 4, reread: 0});
    const {stream, reread} = dashes.geometryPeak;
    assert.equal(dashes.geometryPeak.lastUse.pendingPoints.max, 13);
    for (const mode of [stream, reread]) {
        assert.equal(mode.pendingRows.max, 0);
        assert.equal(mode.pendingPoints.max, 0);
    }
    // Streaming alone retains the four road geometries for the next family.
    assert.equal(stream.points.max, 13);
    assert.equal(reread.rows.max, 1);
    assert.equal(reread.points.max, 4);
    const bounded = run(tile, '--bounded');
    assert.equal(bounded.pointBudget, 4);
    assert.deepEqual(bounded.peakCachedPoints, {stream: 13, firstFit: 3, longest: 4});
    assert.deepEqual(bounded.geometryLoads, {stream: 6, firstFit: 9, longest: 9});
    assert.deepEqual(bounded.pointLoads, {stream: 18, firstFit: 28, longest: 27});
    assert.deepEqual(bounded.allocations.firstFit, bounded.allocations.stream);
    assert.deepEqual(bounded.allocations.longest, bounded.allocations.stream);
    // The newly loaded geometry coexists with the cache until admission.
    assert.equal(bounded.geometryPeak.longest.points.max, 7);
    const zero = run(tile, '--bounded', 'worker-lines', 0);
    assert.deepEqual(zero.peakCachedPoints, {stream: 13, firstFit: 0, longest: 0});
    assert.deepEqual(zero.geometryLoads, {stream: 6, firstFit: 10, longest: 10});
    const full = run(tile, '--bounded', 'worker-lines', 13);
    assert.deepEqual(full.pointLoads, {stream: 18, firstFit: 18, longest: 18});
    const deferred = run(tile, '--atlas');
    assert.deepEqual(deferred.geometryLoads, bounded.geometryLoads);
    assert.deepEqual(deferred.pointLoads, bounded.pointLoads);
    assert.deepEqual(deferred.peakCachedPoints, bounded.peakCachedPoints);
    assert.equal(deferred.peakLivePoints.longest, 7);
    assert.equal(deferred.atlas.requests, 1);
    assert.equal(deferred.atlas.patterns, deferred.atlas.requestedKeys);
    assert.equal(deferred.atlas.peakReferenceRows, 8);
    assert.equal(deferred.atlas.peakReferencePoints, 26);
    assert.equal(deferred.atlas.peakOutputBytes, 1792 + 192);
    assert(deferred.atlas.peakBackingBytes >= deferred.atlas.peakOutputBytes);
    assert.equal(deferred.atlas.runBytes, deferred.atlas.runs * 16);
    const concurrent = run(tile, '--concurrent');
    const {delivery} = concurrent;
    assert.equal(delivery.workers, 1);
    assert.equal(delivery.bytes, 5056);
    assert.equal(delivery.requests, 1);
    assert.equal(concurrent.geometryLoads, deferred.geometryLoads.firstFit);
    assert.equal(delivery.peakBytes.waitingCapacity, deferred.atlas.peakBackingBytes);
    assert.equal(delivery.peakBytes.waitingRuns, deferred.atlas.peakRunBytes);
    assert.equal(delivery.peakBytes.cloneBuffers - delivery.peakBytes.transferBuffers, delivery.bytes);
    assert(Number.isFinite(delivery.peakBytes.readyHeapDelta));
    const mixed = run(tile, '--hybrid');
    assert.equal(mixed.geometryLoads, deferred.geometryLoads.firstFit);
    assert.equal(mixed.delivery.directBytes, delivery.directBytes);
    assert.equal(mixed.delivery.bytes, delivery.bytes);
    const {hybrid, peakBytes} = mixed.delivery;
    assert(hybrid.copiedStores > 0 && hybrid.copiedStores < hybrid.stores);
    assert.equal(peakBytes.hybridBuffers, delivery.directBytes + hybrid.copiedBytes);
    assert.equal(peakBytes.hybridReceived, hybrid.bytes);
    assert(hybrid.bytes >= delivery.bytes && hybrid.bytes < delivery.directBytes);
    // Seven spans and IDs, two offset tables (6 + 3 entries), eleven tag pairs.
    const copied = 7 * (12 + 8) + (6 + 3) * 4 + 11 * 8;
    assert.equal(cache.retainedInputBytes.reuse.indexBytes.median, 0);
    assert.equal(cache.retainedInputBytes.direct.indexBytes.median, copied);
    assert.equal(cache.retainedInputBytes.lastUse.indexBytes.median, copied);
    for (const result of [pipeline, cache, dashes, bounded, zero, full, deferred, run(tile)]) {
        assert.equal(result.buckets, 3);
        assert.equal(result.ranges, 10);
        assert.equal(result.clips, 1);
        assert.equal(result.columns, 1);
        assert.equal(result.vertices, 106);
        assert.equal(result.layoutBytes, 1792);
        assert.equal(result.paintBytes, 192);
        assert.equal(result.dashBytes, 3072);
    }
});

test('streamed dashes preserve atlas order across empty ranges and share later solid rows', {skip}, async () => {
    const {requireGL} = await import('./worker-gl-js.mjs');
    const {fromGeojsonVt} = requireGL('@maplibre/vt-pbf');
    // Two dashed siblings have numeric layer IDs in reverse numeric order.
    // The first row adds two atlas entries despite emitting no vertices.
    // The two solid families should share one additional load per row.
    const tile = fromGeojsonVt({
        transportation: {features: [
            line(1, {empty: true}, [[[8, 9], [8, 9]]]),
            line(1, {}, [[[0, 0], [50, 40]]]),
            line(2, {}, [[[8, 9], [18, 19]]]),
        ]},
    }, {extent: 4096, version: 2});
    const mixed = run(tile, '--dashes', 'worker-dash-order');
    assert.equal(mixed.buckets, 3);
    assert.equal(mixed.ranges, 9);
    assert.equal(mixed.vertices, 32);
    assert.equal(mixed.dashBytes, 1024);
    assert.deepEqual(mixed.geometryLoads, {lastUse: 3, stream: 3, reread: 6});
    assert.equal(mixed.peakCachedRows.reread, 3);
    const bounded = run(tile, '--bounded', 'worker-dash-order', 2);
    assert.deepEqual(bounded.geometryLoads, {stream: 3, firstFit: 7, longest: 7});
    assert.equal(bounded.dashBytes, mixed.dashBytes);
    assert.equal(bounded.vertices, mixed.vertices);
    const deferred = run(tile, '--atlas', 'worker-dash-order', 0);
    assert.deepEqual(deferred.geometryLoads, {stream: 3, firstFit: 9, longest: 9});
    assert.equal(deferred.atlas.patterns, 3);
    assert.equal(deferred.atlas.ranges, 4);
    assert.equal(deferred.atlas.runs, 2);
    assert.equal(deferred.dashBytes, mixed.dashBytes);
});

test('a tile without dashed features never requests atlas positions', {skip}, async () => {
    const {requireGL} = await import('./worker-gl-js.mjs');
    const {fromGeojsonVt} = requireGL('@maplibre/vt-pbf');
    const tile = fromGeojsonVt({
        waterway: {features: [line(1, {}, [[[0, 0], [5, 5]]])]},
    }, {extent: 4096, version: 2});
    const result = run(tile, '--atlas');
    assert.equal(result.buckets, 1);
    assert.equal(result.dashBytes, 0);
    assert.equal(result.atlas.requests, 0);
    assert.equal(result.atlas.runBytes, 0);
    assert.equal(result.atlas.atlasRows, 0);
});
