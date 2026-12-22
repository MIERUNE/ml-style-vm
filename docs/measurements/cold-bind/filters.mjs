// Local host for the filters benchmark on the first Americana tile.
import {readFileSync} from 'node:fs';

const [wasm, stylePath, tilePath] = process.argv.slice(2);
const style = readFileSync(stylePath);
const tile = readFileSync(tilePath);
const source = Buffer.from('openmaptiles');
const input = Buffer.concat([style, tile, source]);
const bench = {
    now: () => performance.now(),
    read_style(p, n) {
        if (input.length !== n) throw new Error('buffer length mismatch');
        input.copy(Buffer.from(api.memory.buffer, p, n));
    },
    print_line: (p, n) => console.log(Buffer.from(api.memory.buffer, p, n).toString()),
};
const api = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(wasm)), {bench}).exports;
api.run_benchmarks(style.length, tile.length, source.length, 14);
