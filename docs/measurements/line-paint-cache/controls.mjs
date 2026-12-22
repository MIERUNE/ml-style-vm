// Compare the four paint phases of the existing Wasm tiles harness.
import {readFileSync} from 'node:fs';

function load(path) {
    let result;
    const bench = {
        now() {
            const t = process.threadCpuUsage();
            return (t.user + t.system) / 1000;
        },
        print_line(ptr, len) {
            const line = Buffer.from(api.memory.buffer, ptr, len).toString();
            const [key, ns] = JSON.parse(line);
            const [dataset, phase] = key.split('/');
            if (phase === 'paint') result[dataset] += ns;
        },
    };
    const api = new WebAssembly.Instance(new WebAssembly.Module(readFileSync(path)), {bench}).exports;
    return () => {
        result = {roads: 0, names: 0};
        api.run_benchmarks();
        return [result.roads, result.names];
    };
}
const [before, after] = process.argv.slice(2).map(load);
console.log('round,six_roads_ns,six_names_ns,seven_roads_ns,seven_names_ns');
for (let i = 0; i < 36; i++) {
    const pair = i % 2 ? [after(), before()].reverse() : [before(), after()];
    if (i >= 6) console.log([i, ...pair.flat()].join(','));
}
