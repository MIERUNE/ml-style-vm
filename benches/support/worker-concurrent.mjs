import {strict as assert} from 'node:assert';
import {on} from 'node:events';
import {hrtime} from 'node:process';
import {Worker, parentPort} from 'node:worker_threads';
import {bufferSizes} from './worker-atlas.mjs';

const elapsed = (start, end = hrtime.bigint()) => Number(end - start) / 1e6;
const stores = views => [...new Set(views.map(view => view.buffer))];

// A transfer detaches an entire ArrayBuffer, including sibling views.
// Keep their relative offsets and overlaps by cropping only the two ends.
function spans(views, sparePercent) {
    const groups = new Map();
    for (const {buffer, byteOffset, byteLength} of views) {
        const end = byteOffset + byteLength;
        const group = groups.get(buffer);
        if (group) {
            group.start = Math.min(group.start, byteOffset);
            group.end = Math.max(group.end, end);
        } else {
            groups.set(buffer, {start: byteOffset, end});
        }
    }
    for (const [buffer, group] of groups) {
        const saved = buffer.byteLength - (group.end - group.start);
        group.pack = saved > 0 && saved * 100 >= sparePercent * buffer.byteLength;
    }
    return groups;
}

export function hybridPacket(views, sparePercent) {
    const groups = spans(views, sparePercent);
    return views.map(view => {
        const group = groups.get(view.buffer);
        if (!group.pack) return view;
        group.copy ??= view.buffer.slice(group.start, group.end);
        return new Uint8Array(group.copy, view.byteOffset - group.start, view.byteLength);
    });
}

// Predict capacity from the sender's original views. The reference may
// store identical bytes at different offsets or in separate buffers.
function hybridSize(views, sparePercent) {
    const groups = spans(views, sparePercent);
    let bytes = 0, copiedBytes = 0, copiedStores = 0;
    for (const [buffer, {start, end, pack}] of groups) {
        bytes += pack ? end - start : buffer.byteLength;
        if (pack) {
            copiedBytes += end - start;
            copiedStores++;
        }
    }
    return {bytes, copiedBytes, copiedStores, stores: groups.size};
}

// One tile per worker. Get any original stores back in the untimed
// acknowledgement so every trial starts from the same source buffers.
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
        case 'paint': {
            views = paint(tile, msg.positions);
            tile = null;
            const ready = {...bufferSizes(views), heap: heap() - base};
            if (msg.sparePercent !== undefined) ready.hybrid = hybridSize(views, msg.sparePercent);
            parentPort.postMessage(ready);
            break;
        }
        case 'prepare': {
            const start = hrtime.bigint();
            if (msg.method === 'hybrid') packet = hybridPacket(views, msg.sparePercent);
            else packet = msg.method === 'direct' ? views : views.map(view => view.slice());
            list = msg.method === 'clone' ? [] : stores(packet);
            parentPort.postMessage(elapsed(start));
            break;
        }
        case 'send':
            parentPort.postMessage({index, packet, start: hrtime.bigint()}, list);
            break;
        case 'ack':
            assert(packet.every(view => view.buffer.detached === (msg.method !== 'clone')), 'Unexpected buffer ownership');
            if (msg.back) {
                assert(msg.back.every(view => !view.buffer.detached));
                for (const [i, view] of views.entries()) {
                    const moved = view === packet[i];
                    assert.equal(view.buffer.detached, moved, 'Split transfer of a shared store');
                    if (moved) views[i] = msg.back[i];
                }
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
    if (ready[0].hybrid) {
        const hybrid = ready.map(row => row.hybrid);
        record('hybridBuffers', capacity + sum(hybrid, 'copiedBytes'));
        record('hybridReceived', sum(hybrid, 'bytes'));
    } else {
        record('cloneBuffers', capacity + 2 * bytes);
    }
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

export async function measureConcurrent({script, binary, styleFile, tiles, limit, rounds, profileHeap, resolve, reference, sparePercent}) {
    assert(Number.isSafeInteger(limit) && limit > 0, 'Invalid WORKER_IN_FLIGHT');
    assert(tiles.length && Number.isSafeInteger(rounds) && rounds > 0);
    const hybrid = sparePercent === undefined ? undefined : {sparePercent, bytes: 0, copiedBytes: 0, copiedStores: 0, stores: 0};
    if (hybrid) assert(Number.isInteger(sparePercent) && sparePercent >= 0 && sparePercent <= 100, 'Invalid WORKER_SPARE_PERCENT');
    const methods = [hybrid ? 'hybrid' : 'clone', 'transfer', 'direct'];
    const width = Math.min(limit, tiles.length);
    const pool = [];
    const peakBytes = {};
    const samples = {};
    for (const method of methods) {
        samples[method] = [];
        samples[method + 'Prep'] = [];
        samples[method + 'Batch'] = [];
        if (hybrid) samples[method + 'Cost'] = [];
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
            const paint = positions => all((lane, i) => lane.ask({op: 'paint', positions: positions[i], sparePercent}));
            async function deliver(method, last, ready, warmup = false) {
                const prep = await all(lane => lane.ask({op: 'prepare', method, sparePercent}));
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
                    const target = method === 'hybrid' ? ready[i].hybrid.bytes : method === 'direct' ? ready[i].capacity : used;
                    assert.equal(capacity, target, 'Receiver backing capacity');
                    for (const [j, view] of original.entries()) {
                        assert.equal(Buffer.compare(msg.packet[j], view), 0, 'Tile buffer ' + j);
                    }
                    if (msg.start < first) first = msg.start;
                    if (end > lastArrival) lastArrival = end;
                    if (!warmup) {
                        const delivery = elapsed(msg.start, end);
                        samples[method].push(delivery);
                        if (hybrid) samples[method + 'Cost'].push(prep[i] + delivery);
                    }
                }
                if (!warmup) {
                    samples[method + 'Prep'].push(...prep);
                    if (lanes.length === width) samples[method + 'Batch'].push(elapsed(first, lastArrival));
                }
                await all((lane, i) => lane.ask({op: 'ack', method, last,
                    back: method === 'direct' || method === 'hybrid' ? received[i].msg.packet : undefined}));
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
                if (hybrid) {
                    for (const [key, value] of Object.entries(ready[i].hybrid)) hybrid[key] += value;
                }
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
        return {workers: width, batches: Math.ceil(tiles.length / width), rounds, requests, buffers, bytes, directBytes,
            ...(hybrid && {hybrid}), peakBytes, ms};
    } finally {
        await Promise.all(pool.map(async ({worker, messages}) => {
            try { await messages.return(); } finally { await worker.terminate(); }
        }));
    }
}
