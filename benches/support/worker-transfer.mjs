import {strict as assert} from 'node:assert';
import {on} from 'node:events';
import {hrtime} from 'node:process';
import {Worker, parentPort, workerData} from 'node:worker_threads';

if (workerData === 'send-tile') {
    parentPort.on('message', ({buffers, move}) => {
        // The monotonic clock is shared across threads in this process.
        const start = hrtime.bigint();
        parentPort.postMessage({buffers, start}, move ? buffers : []);
        parentPort.postMessage(buffers.every(buffer => buffer.detached === move));
    });
}

// The source is a compact snapshot of each tile's used bytes. Populate
// the sender outside the timed interval and keep the originals for checking.
export async function measureTransfer(tiles, rounds) {
    const worker = new Worker(new URL(import.meta.url), {workerData: 'send-tile'});
    const messages = on(worker, 'message');
    const next = async () => (await messages.next()).value[0];
    async function send(tile, move) {
        const buffers = tile.map(buffer => buffer.slice(0));
        worker.postMessage({buffers, move}, buffers);
        const {buffers: received, start} = await next();
        const elapsed = Number(hrtime.bigint() - start) / 1e6;
        assert(await next(), 'Unexpected sender ownership');
        assert.equal(received.length, tile.length);
        for (let i = 0; i < received.length; i++) {
            assert.equal(Buffer.compare(Buffer.from(received[i]), Buffer.from(tile[i])), 0, 'Worker buffer ' + i);
        }
        return elapsed;
    }

    const cloneMs = [], transferMs = [];
    try {
        const warmup = tiles.find(tile => tile.length) ?? [];
        await send(warmup, false);
        await send(warmup, true);
        for (let round = 0; round < rounds; round++) {
            for (const [i, tile] of tiles.entries()) {
                const first = (round + i) % 2 === 0;
                for (const move of [first, !first]) {
                    (move ? transferMs : cloneMs).push(await send(tile, move));
                }
            }
        }
    } finally {
        await messages.return();
        await worker.terminate();
    }
    const buffers = tiles.flat();
    return {buffers: buffers.length, bytes: buffers.reduce((sum, b) => sum + b.byteLength, 0),
        samplesPerMethod: cloneMs.length, cloneMs, transferMs};
}
