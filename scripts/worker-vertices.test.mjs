import {strict as assert} from 'node:assert';
import {execFileSync} from 'node:child_process';
import {test} from 'node:test';

const live = process.env.ML_GL_JS_ROOT && process.env.ML_STYLE_SPEC;

test('shared MVT inputs preserve dynamic lines, both dash buffers and clipped distances', {
    skip: !live && 'Set ML_GL_JS_ROOT and ML_STYLE_SPEC to run the Wasm worker fixture',
}, async () => {
    const {requireGL} = await import('./worker-gl-js.mjs');
    const {fromGeojsonVt} = requireGL('@maplibre/vt-pbf');
    const line = (id, tags, geometry) => ({id, type: 2, tags, geometry});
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
    const run = (...args) => JSON.parse(execFileSync(process.execPath, [
        '--expose-gc', 'benches/worker-vertices.mjs', ...args, 'tests/compatibility/worker-lines.json', '-',
    ], {
        input: tile, encoding: 'utf8',
        env: {...process.env, WARMUP: '0', ROUNDS: '1', WORKER_HEAP: args.includes('--cache') ? '1' : '0'},
    }));
    const pipeline = run('--pipeline');
    const cache = run('--cache');
    assert.equal(pipeline.directLoads, 6);
    assert.equal(cache.directLoads, 6);
    assert.deepEqual(cache.peakCachedRows, {direct: 6, lastUse: 4});
    // Seven spans and IDs, two offset tables (6 + 3 entries), eleven tag pairs.
    const copied = 7 * (12 + 8) + (6 + 3) * 4 + 11 * 8;
    assert.equal(cache.retainedInputBytes.reuse.indexBytes.median, 0);
    assert.equal(cache.retainedInputBytes.direct.indexBytes.median, copied);
    assert.equal(cache.retainedInputBytes.lastUse.indexBytes.median, copied);
    for (const result of [pipeline, cache, run()]) {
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
