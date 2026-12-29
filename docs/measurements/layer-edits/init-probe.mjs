// node init-probe.mjs bright-v9.json base.wasm head.wasm
import {readFileSync} from 'node:fs';
import {threadCpuUsage as cpu} from 'node:process';

const [bright, ...files] = process.argv.slice(2);
if (files.length !== 2) throw new Error('Expected a style and two probe modules');
const modules = files.map(file => new WebAssembly.Instance(new WebAssembly.Module(readFileSync(file))).exports);
const layers = make => Array.from({length: 512}, (_, i) => make(i));
const cases = [
    ['Bright', readFileSync(bright)],
    ['refs', Buffer.from(JSON.stringify({
        version: 8, sources: {v: {type: 'vector', url: 'a'}},
        layers: layers(i => i % 2 ? {id: 'layer' + i, ref: 'layer' + (i - 1)} :
            {id: 'layer' + i, type: 'line', source: 'v', 'source-layer': 's'}),
    }))],
    ['readers', Buffer.from(JSON.stringify({
        version: 8, sources: {}, state: {color: {default: 'red'}},
        layers: layers(i => ({id: 'layer' + i, type: 'background', paint: {'background-color': ['global-state', 'color']}})),
    }))],
];
const median = a => a.toSorted((a, b) => a - b)[Math.floor(a.length / 2)];
for (const [name, bytes] of cases) {
    for (const w of modules) {
        const ptr = w.input(bytes.length);
        new Uint8Array(w.memory.buffer, ptr, bytes.length).set(bytes);
    }
    for (const mode of [0, 1]) {
        const counts = modules.map(w => w.bench(mode));
        if (counts[0] !== counts[1]) throw new Error('Different diagnostic or layer counts');
        const times = [[], []];
        for (let j = -10; j < 51; j++) {
            for (let k = 0; k < 2; k++) {
                const i = (j + k) & 1;
                const w = modules[i];
                const start = cpu();
                for (let p = 0; p < 3; p++) w.bench(mode);
                const t = cpu(start);
                if (j >= 0) times[i].push((t.user + t.system) / 3);
            }
        }
        const ratio = median(times[1].map((t, j) => t / times[0][j]));
        console.log(name, ['validate', 'editor'][mode], counts[0], times.map(median), ratio);
    }
}
