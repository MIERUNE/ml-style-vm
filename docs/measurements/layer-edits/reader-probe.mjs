import {readFileSync} from 'node:fs';
import {threadCpuUsage as cpu} from 'node:process';

const files = process.argv.slice(2);
if (files.length < 2) throw new Error('Pass a baseline and at least one candidate module');
const modules = files.map(file => new WebAssembly.Instance(new WebAssembly.Module(readFileSync(file))).exports);
const median = values => values.toSorted((a, b) => a - b)[Math.floor(values.length / 2)];
const ops = ['init', 'one', 'move', 'toggle', 'pin', 'all', 'batch'];
const counts = [2, 80, 12, 64, 10, 2, 2];

for (const readers of [0, 8, 512]) {
    for (let op = 0; op < ops.length; op++) {
        if ((!readers && [3, 5].includes(op)) || (op === 6 && readers !== 512)) continue;
        const times = modules.map(() => []);
        const count = counts[op];
        for (const m of modules) m.setup(512, readers);
        for (let i = -10; i < 51; i++) {
            const results = new Set();
            for (let k = 0; k < modules.length; k++) {
                const slot = (i + 10 + k) % modules.length;
                const mod = modules[slot];
                const start = cpu();
                const result = mod.run(op, count);
                const elapsed = cpu(start);
                if (i >= 0) times[slot].push((elapsed.user + elapsed.system) / count);
                results.add(result);
            }
            if (results.size !== 1) throw new Error('Different results for ' + ops[op]);
        }
        console.log(JSON.stringify({readers, op: ops[op], files, us: times.map(median),
            ratios: times.map(samples => median(samples.map((v, i) => v / times[0][i])))}));
    }
}
