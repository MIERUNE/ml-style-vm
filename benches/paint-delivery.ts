// Wasm SIMD paint evaluation through synchronous JS delivery on matched MVT features.
import {strict as assert} from 'node:assert';
import {readFileSync} from 'node:fs';
import {buildBenchmark} from './support/build.ts';

const [styleFile, tileFile] = process.argv.slice(2);
if (!tileFile) throw Error('Usage: node benches/paint-delivery.ts STYLE.json TILE.mvt');
const style = readFileSync(styleFile);
const bytes = Buffer.concat([style, readFileSync(tileFile)]);
const binary = buildBenchmark('paint_columns', '+simd128', 'internal-testing', 'example');
const warmup = 80, rounds = 101;
type Timing = {eval: number; output: number; total: number};
const timings = new Map<string, Timing[]>();
const reference = new Map<number, Uint32Array[]>();
const now = () => performance.now();
let memory: WebAssembly.Memory;
const {instance} = await WebAssembly.instantiate(binary, {bench: {
    read(ptr: number, length: number) {
        assert.equal(length, bytes.length);
        new Uint8Array(memory.buffer, ptr, length).set(bytes);
    },
    now,
    receive(ptr: number, length: number, n: number, copy: number) {
        const buffer = memory.buffer;
        const table = new Uint32Array(buffer, ptr, length);
        const columns: Float32Array[] = [];
        for (let i = 0; i < length; i += 2) {
            const view = new Float32Array(buffer, table[i], table[i + 1]);
            columns.push(copy ? view.slice() : view);
        }
        const end = now();
        // Check all bits, including signed zero, before returning control to Wasm.
        // Only the reference copies survive this call.
        const words = columns.map(a => new Uint32Array(a.buffer, a.byteOffset, a.length));
        const expected = reference.get(n);
        if (!expected) {
            reference.set(n, words.map(a => a.slice()));
        } else {
            assert.equal(words.length, expected.length);
            for (let i = 0; i < words.length; i++) {
                const actual = words[i];
                const ref = expected[i];
                assert.equal(actual.length, ref.length);
                for (let j = 0; j < ref.length; j++) {
                    if (actual[j] !== ref[j]) throw Error(`Unexpected output at endpoint count ${n}, column ${i}, word ${j}`);
                }
            }
        }
        return end;
    },
    sample(n: number, round: number, mode: number, copy: number, evaluation: number, output: number) {
        if (round < 0) return;
        const key = [n, copy, mode].join('/');
        const samples = timings.get(key) ?? [];
        assert.equal(samples.length, round);
        samples.push({eval: evaluation * 1000, output: output * 1000, total: (evaluation + output) * 1000});
        timings.set(key, samples);
    },
}});
memory = instance.exports.memory as WebAssembly.Memory;
const run = instance.exports.run;
assert.ok(typeof run === 'function');
run(bytes.length, style.length, warmup, rounds);
assert.ok(reference.size, 'no matched numeric or color paint');
const median = (a: number[]) => Number(a.sort((x, y) => x - y)[a.length >> 1].toFixed(3));
for (const [n, columns] of reference) {
    for (const copy of [0, 1]) {
        const [packed, typed, direct] = [0, 1, 2].map(mode => {
            const samples = timings.get([n, copy, mode].join('/'))!;
            assert.equal(samples.length, rounds);
            return samples;
        });
        const summarize = (samples: Timing[]) => ({
            eval: median(samples.map(x => x.eval)),
            output: median(samples.map(x => x.output)),
            total: median(samples.map(x => x.total)),
        });
        const change = (a: Timing[], b: Timing[], k: keyof Timing) => median(a.map((v, i) => (v[k] / b[i][k] - 1) * 100));
        console.log(JSON.stringify({endpoints: n, mode: copy ? 'copy' : 'view', columns: columns.length,
            bytes: columns.reduce((total, c) => total + c.byteLength, 0), pairs: rounds,
            packedUs: summarize(packed), typedUs: summarize(typed), directUs: summarize(direct),
            evalPct: change(typed, packed, 'eval'), totalPct: change(typed, packed, 'total'),
            directVsTypedPct: change(direct, typed, 'total'), directVsPackedPct: change(direct, packed, 'total')}));
    }
}
