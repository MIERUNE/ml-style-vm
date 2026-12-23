// Run the styles benchmark on two offline fill layers. Only the style parse
// time is used. The benchmark itself checks the evaluation results.
import {readFileSync} from 'node:fs';

const modules = process.argv.slice(2).map(path => new WebAssembly.Module(readFileSync(path)));
if (modules.length !== 2) throw new Error('Pass the baseline and candidate styles Wasm binaries.');

function style(kind, order) {
    const keys = Array.from({length: 4096}, (_, i) => kind === 'number' ? i : 'k' + String(i).padStart(4, '0'));
    if (order === 'mixed') {
        const input = keys.slice();
        for (let i = 0; i < keys.length; i++) keys[i] = input[(5 * i + 3) % keys.length];
    } else if (order === 'shuffle' || order === 'multi') {
        // Use the same permutation as matches.rs.
        let state = 884991;
        for (let i = keys.length - 1; i > 0; i--) {
            state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
            const j = Math.floor(state * (i + 1) / 2 ** 32);
            [keys[i], keys[j]] = [keys[j], keys[i]];
        }
    }
    const arms = [];
    const width = order === 'multi' ? 256 : keys.length;
    for (let start = 0; start < keys.length; start += width) {
        arms.push(keys.slice(start, start + width), (start + width) / keys.length);
    }
    const layers = [0, 1].map(i => ({
        id: 'layer' + i, type: 'fill', source: 'v', 'source-layer': 'areas',
        paint: {'fill-opacity': ['match', ['get', 'key' + i], ...arms, 0]},
    }));
    return Buffer.from(JSON.stringify({version: 8, sources: {v: {type: 'vector', tiles: []}}, layers}));
}

function run(module, input) {
    let time;
    const instance = new WebAssembly.Instance(module, {bench: {
        now: () => performance.now(),
        read_style(ptr, len) {
            if (len !== input.length) throw new Error('Unexpected style buffer length');
            new Uint8Array(instance.exports.memory.buffer, ptr, len).set(input);
        },
        print_line(ptr, len) {
            const line = Buffer.from(instance.exports.memory.buffer, ptr, len).toString();
            const match = line.match(/2 layers, Style::parse_lenient ([.\d]+) us/);
            if (match) time = Number(match[1]);
        },
    }});
    instance.exports.run_benchmarks(input.length, 0, 0, 0);
    if (!(time > 0)) throw new Error('Missing style parse time');
    return time;
}

for (const kind of ['number', 'string']) {
    for (const order of ['sorted', 'mixed', 'shuffle', 'multi']) {
        const input = style(kind, order);
        const changes = [];
        for (let i = 0; i < 19; i++) {
            const times = [];
            for (const side of [i % 2, 1 - i % 2]) times[side] = run(modules[side], input);
            if (i >= 4) changes.push(100 * (times[1] / times[0] - 1));
        }
        changes.sort((a, b) => a - b);
        console.log(kind, order, changes[7].toFixed(1) + '%', changes.filter(x => x < 0).length, 'of 15 faster');
    }
}
