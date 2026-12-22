import {strict as assert} from 'node:assert';
import {execFileSync} from 'node:child_process';
import {test} from 'node:test';
import {GeometryPeak} from '../benches/support/worker-peak.mjs';
import {measureTransfer} from '../benches/support/worker-transfer.mjs';

const live = process.env.ML_GL_JS_ROOT && process.env.ML_STYLE_SPEC;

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

function run(input, mode, style = 'worker-lines') {
    const profile = mode === '--cache' ? '1' : '0';
    return JSON.parse(execFileSync(process.execPath, [
        '--expose-gc', 'benches/worker-vertices.mjs', ...(mode ? [mode] : []), `tests/compatibility/${style}.json`, '-',
    ], {
        input, encoding: 'utf8',
        env: {...process.env, WARMUP: '0', ROUNDS: '1',
            WORKER_HEAP: profile, WORKER_PEAK: mode === '--dashes' ? '1' : profile, WORKER_TRANSFER: profile},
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
    // Seven spans and IDs, two offset tables (6 + 3 entries), eleven tag pairs.
    const copied = 7 * (12 + 8) + (6 + 3) * 4 + 11 * 8;
    assert.equal(cache.retainedInputBytes.reuse.indexBytes.median, 0);
    assert.equal(cache.retainedInputBytes.direct.indexBytes.median, copied);
    assert.equal(cache.retainedInputBytes.lastUse.indexBytes.median, copied);
    for (const result of [pipeline, cache, dashes, run(tile)]) {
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
});
