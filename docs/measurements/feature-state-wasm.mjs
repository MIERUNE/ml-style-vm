// Usage: node feature-state-wasm.mjs base/evaluate.wasm head/evaluate.wasm
import {readFileSync} from 'node:fs';
const [base, head] = process.argv.slice(2).map(p => new WebAssembly.Module(readFileSync(p)));
const run = module => {
    const lines = []; const dec = new TextDecoder();
    const inst = new WebAssembly.Instance(module, {bench: {now: () => performance.now(),
        print_line(ptr, len) { lines.push(dec.decode(new Uint8Array(inst.exports.memory.buffer, ptr, len))); }}});
    inst.exports.run_feature_state();
    return new Map(lines.map(l => { const m = l.match(/^fs (\S+)\s+([\d.]+)/); return [m[1], +m[2]]; }));
};
const acc = new Map();
for (let i = 0; i < 6; i++) for (const [tag, mod] of (i % 2 ? [['head', head], ['base', base]] : [['base', base], ['head', head]]))
    for (const [k, v] of run(mod)) { const a = acc.get(k) ?? {base: [], head: []}; a[tag].push(v); acc.set(k, a); }
const med = xs => xs.sort((a, b) => a - b)[xs.length >> 1];
console.log('case\tbase ns\thead ns\tratio');
for (const [k, {base, head}] of acc) console.log(`${k}\t${med(base).toFixed(1)}\t${med(head).toFixed(1)}\t${(med(head) / med(base)).toFixed(2)}`);
