import {readFileSync} from 'node:fs';
import {buildBenchmark} from './support/build.ts';

const files = process.argv.slice(2).map(path => readFileSync(path));
if (files.length < 2) throw Error('Expected STYLE TILE...');
const binary = buildBenchmark('columnar', '+simd128', 'internal-testing');
const instance = new WebAssembly.Instance(new WebAssembly.Module(binary), {
    bench: {
        now: () => performance.now(),
        size: (i: number) => files[i].length,
        load(i: number, ptr: number) {
            new Uint8Array(memory.buffer, ptr, files[i].length).set(files[i]);
        },
        print_line(ptr: number, length: number) {
            console.log(Buffer.from(memory.buffer, ptr, length).toString());
        },
    },
});
const memory = instance.exports.memory as WebAssembly.Memory;
(instance.exports.run as Function)(files.length);
