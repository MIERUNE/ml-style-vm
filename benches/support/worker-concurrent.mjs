import {strict as assert} from 'node:assert';
import {on} from 'node:events';
import {hrtime} from 'node:process';
import {Worker, parentPort} from 'node:worker_threads';
import {bufferSizes} from './worker-atlas.mjs';

const elapsed = (start, end = hrtime.bigint()) => Number(end - start) / 1e6;
const stores = views => [...new Set(views.map(view => view.buffer))];
const methods = ['clone', 'transfer', 'direct'];

// One tile per worker. Keep the source views for repeated trials. Direct
// transfers get the original stores back in the untimed acknowledgement.
export function serveTiles(build, paint, profileHeap) {
    const heap = () => {
        if (!profileHeap) return 0;
        global.gc();
        return process.memoryUsage().heapUsed;
    };
    let tile, views, packet, list, base, index;
    parentPort.on('message', msg => {
        switch (msg.op) {
        case 'build': {
            index = msg.index;
            base = heap();
            const result = build(msg.input);
            tile = result.tile;
            const {dependencies, bytes} = result.request;
            parentPort.postMessage({index, dependencies, runBytes: bytes, wasm: result.wasm,
                ...bufferSizes(tile.buffers), heap: heap() - base});
            break;
        }
        case 'paint':
            views = paint(tile, msg.positions);
            tile = null;
            parentPort.postMessage({...bufferSizes(views), heap: heap() - base});
            break;
        case 'prepare': {
            const start = hrtime.bigint();
            packet = msg.method === 'direct' ? views : views.map(view => view.slice());
            list = msg.method === 'clone' ? [] : stores(packet);
            parentPort.postMessage(elapsed(start));
            break;
        }
        case 'send':
            parentPort.postMessage({index, packet, start: hrtime.bigint()}, list);
            break;
        case 'ack':
            assert(packet.every(view => view.buffer.detached === (msg.method !== 'clone')), 'Unexpected buffer ownership');
            if (msg.method === 'direct') {
                assert(msg.back.every(view => !view.buffer.detached));
                views = msg.back;
            }
            packet = list = null;
            if (msg.last) views = null;
            parentPort.postMessage(index);
            break;
        default:
            throw Error('Unknown tile operation');
        }
    });
}

// Each row is a simultaneous snapshot at a barrier. Sum the active workers
// before taking maxima. Different tiles can have very different peaks.
export function recordBatch(peaks, waiting, ready, profileHeap) {
    const sum = (group, key) => group.reduce((total, row) => total + row[key], 0);
    const record = (key, value) => { peaks[key] = Math.max(peaks[key] ?? value, value); };
    record('waitingUsed', sum(waiting, 'used'));
    record('waitingCapacity', sum(waiting, 'capacity'));
    record('waitingRuns', sum(waiting, 'runBytes'));
    const bytes = sum(ready, 'used'), capacity = sum(ready, 'capacity');
    record('readyUsed', bytes);
    record('readyCapacity', capacity);
    // A transfer moves the packed copy. A clone leaves a second copy
    // in the sender until the entire batch has arrived.
    record('transferBuffers', capacity + bytes);
    record('cloneBuffers', capacity + 2 * bytes);
    if (profileHeap) {
        record('waitingHeapDelta', sum(waiting, 'heap'));
        record('readyHeapDelta', sum(ready, 'heap'));
    }
    return bytes;
}

function summary(values) {
    values.sort((a, b) => a - b);
    const n = values.length;
    return {samples: n, median: (values[(n - 1) >> 1] + values[n >> 1]) / 2, p95: values[Math.ceil(n * 0.95) - 1]};
}

export async function measureConcurrent({script, binary, styleFile, tiles, limit, rounds, profileHeap, resolve, reference}) {
    assert(Number.isSafeInteger(limit) && limit > 0, 'Invalid WORKER_IN_FLIGHT');
    assert(tiles.length && Number.isSafeInteger(rounds) && rounds > 0);
    const width = Math.min(limit, tiles.length);
    const pool = [];
    const peakBytes = {};
    const samples = {};
    for (const method of methods) {
        samples[method] = [];
        samples[method + 'Prep'] = [];
        samples[method + 'Batch'] = [];
    }
    let buffers = 0, bytes = 0, directBytes = 0, requests = 0;
    try {
        for (let i = 0; i < width; i++) {
            const worker = new Worker(script, {argv: ['--concurrent', styleFile], workerData: {task: 'build-tile', binary}});
            const messages = on(worker, 'message');
            pool.push({worker, messages, async ask(msg) {
                const list = msg.back ? stores(msg.back) : [];
                worker.postMessage(msg, list);
                assert(list.every(buffer => buffer.detached));
                return (await messages.next()).value[0];
            }});
        }
        for (let offset = 0; offset < tiles.length; offset += width) {
            const lanes = pool.slice(0, tiles.length - offset);
            const all = fn => Promise.all(lanes.map(fn));
            const expected = lanes.map((_, i) => reference(offset + i));
            const start = () => all((lane, i) =>
                lane.ask({op: 'build', index: offset + i, input: tiles[offset + i]}));
            const paint = positions => all((lane, i) => lane.ask({op: 'paint', positions: positions[i]}));
            async function deliver(method, last, ready, warmup = false) {
                const prep = await all(lane => lane.ask({op: 'prepare', method}));
                const received = await all(async lane => {
                    const msg = await lane.ask({op: 'send'});
                    return {msg, end: hrtime.bigint()};
                });
                // All timestamps precede byte checks and acknowledgements.
                let first = received[0].msg.start, lastArrival = received[0].end;
                for (const [i, {msg, end}] of received.entries()) {
                    assert.equal(msg.index, offset + i);
                    const original = expected[i].buffers;
                    assert.equal(msg.packet.length, original.length);
                    const {used, capacity} = bufferSizes(msg.packet);
                    assert.equal(used, ready[i].used);
                    assert.equal(capacity, method === 'direct' ? ready[i].capacity : used);
                    for (const [j, view] of original.entries()) {
                        assert.equal(Buffer.compare(msg.packet[j], view), 0, 'Tile buffer ' + j);
                    }
                    if (msg.start < first) first = msg.start;
                    if (end > lastArrival) lastArrival = end;
                    if (!warmup) samples[method].push(elapsed(msg.start, end));
                }
                if (!warmup) {
                    samples[method + 'Prep'].push(...prep);
                    if (lanes.length === width) samples[method + 'Batch'].push(elapsed(first, lastArrival));
                }
                await all((lane, i) => lane.ask({op: 'ack', method, last,
                    back: method === 'direct' ? received[i].msg.packet : undefined}));
            }
            if (!offset) {
                await start();
                const ready = await paint(expected.map(tile => tile.positions));
                for (const method of methods) await deliver(method, method === methods.at(-1), ready, true);
            }
            const waiting = await start();
            // Allocate in manifest order regardless of worker completion order.
            const positions = waiting.map(({index, dependencies}, i) => {
                assert.equal(index, offset + i);
                const keys = Object.keys(dependencies);
                assert.deepEqual(keys, Object.keys(expected[i].positions));
                if (keys.length) requests++;
                const found = resolve(dependencies);
                assert.deepEqual(found, expected[i].positions);
                return found;
            });
            const ready = await paint(positions);
            bytes += recordBatch(peakBytes, waiting, ready, profileHeap);
            for (const [i, tile] of expected.entries()) {
                buffers += tile.buffers.length;
                directBytes += ready[i].capacity;
                lanes[i].wasm = waiting[i].wasm;
            }
            // Six rounds cover all orders. Rotate the first order by batch.
            for (let r = 0; r < rounds; r++) {
                const turn = (offset / width + r) % 6;
                for (let j = 0; j < 3; j++) {
                    const method = methods[(turn + (turn < 3 ? j : 2 - j)) % 3];
                    await deliver(method, r + 1 === rounds && j === 2, ready);
                }
            }
        }
        peakBytes.wasm = pool.reduce((total, lane) => total + lane.wasm, 0);
        const ms = Object.fromEntries(Object.entries(samples).map(([name, values]) => [name, summary(values)]));
        return {workers: width, batches: Math.ceil(tiles.length / width), rounds, requests, buffers, bytes, directBytes, peakBytes, ms};
    } finally {
        await Promise.all(pool.map(async ({worker, messages}) => {
            try { await messages.return(); } finally { await worker.terminate(); }
        }));
    }
}
