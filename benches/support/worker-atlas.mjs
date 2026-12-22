import {strict as assert} from 'node:assert';
import {on} from 'node:events';
import {Worker, parentPort, workerData} from 'node:worker_threads';

// Each binder can switch patterns at different vertices. Own the ends and
// three zoom keys, without retaining features or borrowing Wasm memory.
export class DashRuns {
    end = 0;
    ids = new Map();
    ranges = 0;

    constructor(binders) {
        this.layers = binders.map(binder => ({binder, words: []}));
    }

    id(key) {
        if (!this.ids.has(key)) this.ids.set(key, this.ids.size);
        return this.ids.get(key);
    }

    append(end, dashes) {
        assert(end >= this.end);
        if (end === this.end) return;
        this.end = end;
        for (const {binder, words} of this.layers) {
            const keys = dashes[binder.layerId];
            const a = this.id(keys.min), b = this.id(keys.mid), c = this.id(keys.max);
            const n = words.length;
            if (n && words[n - 3] === a && words[n - 2] === b && words[n - 1] === c) {
                words[n - 4] = end;
            } else {
                words.push(end, a, b, c);
            }
            this.ranges++;
        }
    }

    seal() {
        this.keys = [...this.ids.keys()];
        this.ids = null;
        this.bytes = 0;
        for (const layer of this.layers) {
            layer.words = Uint32Array.from(layer.words);
            this.bytes += layer.words.byteLength;
            assert.equal(layer.binder.zoomInPaintVertexArray.length, 0);
            assert.equal(layer.binder.zoomOutPaintVertexArray.length, 0);
        }
    }

    paint(dashPositions) {
        for (const key of this.keys) assert(dashPositions[key], 'Missing dash position ' + key);
        for (const {binder, words} of this.layers) {
            const triple = {};
            const feature = {dashes: {[binder.layerId]: triple}};
            for (let i = 0; i < words.length; i += 4) {
                triple.min = this.keys[words[i + 1]];
                triple.mid = this.keys[words[i + 2]];
                triple.max = this.keys[words[i + 3]];
                binder.populatePaintArray(words[i], feature, {dashPositions});
            }
        }
    }
}

// A separate thread owns the style-wide GL JS atlas. Only the final
// verification request sends pixels back to the tile builder.
if (workerData === 'dash-atlas') {
    const {workerModule} = await import('../../scripts/worker-gl-js.mjs');
    const {atlasPositions, createSharedAtlas} = await workerModule({buckets: true});
    const atlas = createSharedAtlas();
    parentPort.on('message', dependencies => {
        if (dependencies) parentPort.postMessage(atlasPositions(dependencies, atlas));
        else parentPort.postMessage({nextRow: atlas.nextRow, data: atlas.data, entries: atlas.dashEntry});
    });
}

// GL JS visits families in source-layer order. The VM can emit them in
// a different order, notably with integer layer IDs.
export function dashRequest(tile, families) {
    const dependencies = {};
    let bytes = 0, ranges = 0;
    for (const id of families.keys()) {
        const item = tile.buckets.get(id);
        if (!item) continue;
        const {runs, dashDependencies} = item.result;
        Object.assign(dependencies, dashDependencies);
        ranges += runs.ranges;
        bytes += runs.bytes;
    }
    return {dependencies, bytes, ranges};
}

export function bufferSizes(views) {
    const stores = new Set(views.map(view => view.buffer));
    const size = (n, buffer) => n + buffer.byteLength;
    return {used: views.reduce(size, 0), capacity: [...stores].reduce(size, 0)};
}

// Each policy starts cold. Process one tile at a time so the benchmark
// never queues an entire traversal of buffers while waiting for replies.
export async function replayAtlas(atlas, families, tileCount, build, check) {
    const worker = new Worker(new URL(import.meta.url), {workerData: 'dash-atlas'});
    const messages = on(worker, 'message');
    async function request(dependencies) {
        worker.postMessage(dependencies);
        return (await messages.next()).value[0];
    }
    const stats = {requests: 0, requestedKeys: 0, ranges: 0, runs: 0, runBytes: 0, peakRunBytes: 0,
        peakOutputBytes: 0, peakBackingBytes: 0, peakReferenceRows: 0, peakReferencePoints: 0};
    try {
        for (let i = 0; i < tileCount; i++) {
            const tile = {index: i, atlas, positions: {}, pendingRows: 0, pendingPoints: 0, buckets: new Map(), buffers: []};
            build(tile);
            const {dependencies, bytes, ranges} = dashRequest(tile, families);
            stats.ranges += ranges;
            const keys = Object.keys(dependencies);
            assert.deepEqual(keys, Object.keys(tile.positions), 'Shared atlas request order');
            if (!keys.length) {
                assert.equal(tile.buckets.size, 0);
                continue;
            }
            stats.requests++;
            stats.requestedKeys += keys.length;
            stats.runs += bytes / 16;
            stats.runBytes += bytes;
            stats.peakRunBytes = Math.max(stats.peakRunBytes, bytes);
            stats.peakReferenceRows = Math.max(stats.peakReferenceRows, tile.pendingRows);
            stats.peakReferencePoints = Math.max(stats.peakReferencePoints, tile.pendingPoints);
            const positions = await request(dependencies);
            // Keep all ordinary layout and paint buffers through the wait.
            // GL JS can reserve more capacity than the live vertex ranges.
            const {used, capacity} = bufferSizes(tile.buffers);
            stats.peakOutputBytes = Math.max(stats.peakOutputBytes, used);
            stats.peakBackingBytes = Math.max(stats.peakBackingBytes, capacity);
            assert.deepEqual(positions, tile.positions, 'Shared dash positions');
            for (const [id, {result, ref}] of tile.buckets) {
                result.runs.paint(positions);
                check(families.get(id), result.bucket, ref.bucket);
            }
        }
        const {nextRow, data, entries} = await request(null);
        assert.equal(nextRow, atlas.nextRow);
        assert.deepEqual(entries, atlas.dashEntry);
        assert.equal(Buffer.compare(data, atlas.data), 0, 'Shared atlas pixels');
        return {...stats, patterns: Object.keys(entries).length, atlasRows: nextRow};
    } finally {
        await messages.return();
        await worker.terminate();
    }
}
