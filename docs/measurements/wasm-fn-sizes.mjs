// Usage: node fnsize.mjs base.wasm head.wasm — per-function body size diff via the name section.
import {readFileSync} from 'node:fs';

function leb(buf, pos) {
    let result = 0, shift = 0, byte;
    do { byte = buf[pos++]; result += (byte & 0x7f) * 2 ** shift; shift += 7; } while (byte & 0x80);
    return [result, pos];
}

function sizes(path) {
    const buf = readFileSync(path);
    let pos = 8, imports = 0, bodies = [], names = new Map();
    while (pos < buf.length) {
        const id = buf[pos++];
        let len; [len, pos] = leb(buf, pos);
        const end = pos + len;
        if (id === 2) {
            let n, p = pos; [n, p] = leb(buf, p);
            for (let i = 0; i < n; i++) {
                let l; [l, p] = leb(buf, p); p += l; [l, p] = leb(buf, p); p += l;
                const kind = buf[p++];
                if (kind === 0) { imports++; [, p] = leb(buf, p); }
                else if (kind === 1) { p += 1; const f = buf[p++]; [, p] = leb(buf, p); if (f & 1) [, p] = leb(buf, p); }
                else if (kind === 2) { const f = buf[p++]; [, p] = leb(buf, p); if (f & 1) [, p] = leb(buf, p); }
                else if (kind === 3) { p += 2; }
                else if (kind === 4) { p += 1; [, p] = leb(buf, p); }
            }
        } else if (id === 10) {
            let n, p = pos; [n, p] = leb(buf, p);
            for (let i = 0; i < n; i++) { let l; [l, p] = leb(buf, p); bodies.push(l); p += l; }
        } else if (id === 0) {
            let l, p = pos; [l, p] = leb(buf, p);
            const name = buf.subarray(p, p + l).toString(); p += l;
            if (name === 'name') {
                while (p < end) {
                    const sub = buf[p++]; let sl; [sl, p] = leb(buf, p); const se = p + sl;
                    if (sub === 1) {
                        let n; [n, p] = leb(buf, p);
                        for (let i = 0; i < n; i++) { let idx, nl; [idx, p] = leb(buf, p); [nl, p] = leb(buf, p); names.set(idx, buf.subarray(p, p + nl).toString()); p += nl; }
                    }
                    p = se;
                }
            }
        }
        pos = end;
    }
    const out = new Map();
    bodies.forEach((size, i) => {
        const name = (names.get(i + imports) ?? `#${i + imports}`).replace(/17h[0-9a-f]{16}E$/, '');
        out.set(name, (out.get(name) ?? 0) + size);
    });
    return out;
}

const [a, b] = process.argv.slice(2).map(sizes);
const rows = [];
for (const k of new Set([...a.keys(), ...b.keys()])) {
    const d = (b.get(k) ?? 0) - (a.get(k) ?? 0);
    if (d) rows.push([d, a.get(k) ?? 0, b.get(k) ?? 0, k]);
}
rows.sort((x, y) => Math.abs(y[0]) - Math.abs(x[0]));
console.log(`functions ${a.size} -> ${b.size}, total ${[...a.values()].reduce((s, v) => s + v, 0)} -> ${[...b.values()].reduce((s, v) => s + v, 0)}`);
for (const r of rows.slice(0, 40)) console.log(r.slice(0, 3).join('\t'), r[3].slice(0, 140));
