import {readFileSync} from 'node:fs';
import {resolve} from 'node:path';
import {createRequire} from 'node:module';
import {deepStrictEqual, ok} from 'node:assert';
import {buildBenchmark} from './support/build.ts';

const [dir, file, source, z, tile, modules] = process.argv.slice(2);
const zoom = Number(z);
if (!modules || !Number.isInteger(zoom)) throw Error('Usage: node benches/boundary.ts SPEC STYLE SOURCE ZOOM TILE NODE_MODULES');
const load = (path: string) => JSON.parse(readFileSync(path, 'utf8'));
const version = load(resolve(dir, 'package.json')).version;
deepStrictEqual(version, '27.6.0');
const {featureFilter, normalizePropertyExpression, latest} = createRequire(import.meta.url)(resolve(dir));
const style = load(file);
ok(!style.state, 'Global state is unsupported');
const warmup = 80,
    rounds = 61;
const globals = {zoom};
type Feature = {type: number; id?: number; properties: Record<string, unknown>};
type Expr = {evaluate: (globals: {zoom: number}, f?: Feature) => unknown};
type Layer = {id: string; filter: number; fixed: Expr[]; upper: Expr[]; dynamic: Expr[]};
type Group = {
    features: Feature[];
    filters: ((g: typeof globals, f: Feature) => boolean)[];
    layers: Layer[];
    keys: string[];
};
const prepared = new Map<string, Group>();
const groups = new Map<string, unknown[]>();
for (const layer of style.layers) {
    const name = layer['source-layer'];
    ok(!Array.isArray(layer.layout?.visibility), 'Dynamic visibility is unsupported');
    if (
        layer.source !== source ||
        !name ||
        zoom < layer.minzoom ||
        zoom >= layer.maxzoom ||
        layer.layout?.visibility === 'none'
    )
        continue;
    if (!prepared.has(name)) {
        prepared.set(name, {features: [], filters: [], layers: [], keys: []});
        groups.set(name, []);
    }
    const group = prepared.get(name)!;
    const key = JSON.stringify(layer.filter ?? true);
    if (!group.keys.includes(key)) {
        const predicate = featureFilter(layer.filter, layer.id);
        ok(!predicate.needGeometry, layer.id);
        group.keys.push(key);
        group.filters.push(predicate.filter);
    }
    const row: Layer = {id: layer.id, filter: group.keys.indexOf(key), fixed: [], upper: [], dynamic: []};
    const desc = {id: layer.id, fixed: [] as string[][], upper: [] as string[][], dynamic: [] as string[][]};
    for (const section of ['paint', 'layout']) {
        for (const [name, value] of Object.entries(layer[section] ?? {})) {
            const spec = latest[section + '_' + layer.type]?.[name];
            if (!['number', 'color', 'formatted'].includes(spec?.type)) continue;
            const expr = normalizePropertyExpression(value, layer.id + '.' + name, spec);
            const bucket = ['constant', 'camera'].includes(expr.kind) ? 'fixed' : 'dynamic';
            row[bucket].push(expr);
            desc[bucket].push([section, name]);
            if (expr.kind === 'composite') {
                row.upper.push(expr);
                desc.upper.push([section, name]);
            }
        }
    }
    group.layers.push(row);
    groups.get(name)!.push(desc);
}

const active: Group[] = [];
function filter(g: Group) {
    return g.filters.map((test) => {
        const matches: number[] = [];
        for (let i = 0; i < g.features.length; i++) if (test(globals, g.features[i])) matches.push(i);
        return matches;
    });
}
const header = Buffer.from(
    JSON.stringify({style, source, zoom, groups: Array.from(groups, ([name, layers]) => ({name, layers}))}),
);
const requireDeps = createRequire(resolve(modules, 'boundary.cjs'));
const {VectorTile} = requireDeps('@mapbox/vector-tile');
const {PbfReader} = requireDeps('pbf');
const raw = readFileSync(tile);
const bytes = Buffer.concat([header, raw]);
const mod = new WebAssembly.Module(buildBenchmark('boundary', '+simd128', 'internal-testing'));
const upper = {zoom: zoom + 1};
const encoder = new TextEncoder();
const sink: any[] = [];
const now = () => performance.now();
let js: number[], size: number[], packed: ArrayBufferView[];
let numbers: Float32Array, colors: Float32Array, text: Uint8Array, ends: Uint32Array, ids: Uint32Array;
function javascript(preflight = false) {
    const start = now();
    const layers = new VectorTile(new PbfReader(raw)).layers;
    for (const [name, layer] of Object.entries<any>(layers)) {
        const features = new Array(layer.length);
        for (let i = 0; i < layer.length; i++) features[i] = layer.feature(i);
        const g = prepared.get(name);
        if (g) g.features = features;
    }
    const built = now();
    let written = 0, k = 0, composite = 0, expressions = 0;
    for (const g of active) {
        const matches = filter(g);
        for (const l of g.layers) {
            const rows = matches[l.filter];
            if (preflight) {
                k += 1 + rows.length;
                expressions += l.upper.length;
                composite += rows.length * l.upper.length;
            } else {
                ids[k++] = rows.length;
                ids.set(rows, k);
                k += rows.length;
            }
            for (const e of l.fixed) sink[written++] = e.evaluate(globals);
            if (l.dynamic.length) for (const id of rows)
                for (const e of l.dynamic) sink[written++] = e.evaluate(globals, g.features[id]);
            if (l.upper.length) for (const id of rows)
                for (const e of l.upper) sink[written++] = e.evaluate(upper, g.features[id]);
        }
    }
    const evaluated = now();
    if (preflight) {
        ok(k && written);
        console.log({expressions, composite, written});
        ids = new Uint32Array(k);
        numbers = new Float32Array(written);
        colors = new Float32Array(written * 4);
        ends = new Uint32Array(written);
        text = new Uint8Array(sink.reduce((n,v) => n + (typeof v === 'string' ? Buffer.byteLength(v) :
            v.sections?.reduce((a:number,s:any) => a + Buffer.byteLength(s.text),0) ?? 0),0));
    }
    let n=0,c=0,t=0,e=0;
    for (let i=0; i<written; i++) {
        const v = sink[i];
        if (typeof v === 'number') numbers[n++] = v;
        else if (typeof v.r === 'number') {
            colors[c++] = v.r;
            colors[c++] = v.g;
            colors[c++] = v.b;
            colors[c++] = v.a;
        } else {
            if (typeof v === 'string') t += encoder.encodeInto(v,text.subarray(t)).written;
            else for (const s of v.sections) t += encoder.encodeInto(s.text,text.subarray(t)).written;
            ends[e++] = t;
        }
    }
    const end = now();
    js = [built-start,evaluated-built,end-evaluated,end-start];
    if (preflight) size = [n,c,t,e,k];
    deepStrictEqual([n,c,t,e,k],size);
}
const initial = new VectorTile(new PbfReader(raw));
for (const [name,g] of prepared) if (initial.layers[name]) active.push(g);
javascript(true);
console.log({size});
for (const copy of [false,true]) {
    console.log(copy ? 'slice' : 'view', 'p25 / median / p75');
    const trials: number[][] = [];
    const instance = new WebAssembly.Instance(mod, {bench:{
        now, javascript,
        read(p:number) { new Uint8Array(memory.buffer,p,bytes.length).set(bytes); },
        transfer(p:number) { new Uint8Array(memory.buffer,p,raw.length).set(raw); },
        receive(a:number,n:number,b:number,c:number,d:number,t:number,f:number,e:number,h:number,k:number) {
            const views = [new Float32Array(memory.buffer,a,n), new Float32Array(memory.buffer,b,c),
                new Uint8Array(memory.buffer,d,t), new Uint32Array(memory.buffer,f,e), new Uint32Array(memory.buffer,h,k)];
            packed = copy ? views.map(v=>v.slice()) : views;
        },
        sample(...times:number[]) {
            const expected = [numbers,colors,text,ends,ids];
            for (let j=0;j<5;j++) {
                const v = packed[j] as any;
                deepStrictEqual(v.length,size[j]);
                for (let i=0;i<v.length;i++) {
                    const x = expected[j][i];
                    if (v[i] !== x && !(j<2 && Math.abs(v[i]-x)<=1e-6*Math.max(1,Math.abs(x))))
                        throw Error('buffer '+j+' at '+i+' '+v[i]+' vs '+x);
                }
            }
            trials.push([...js,...times,times[0]+times[1]+times[2],js[3]/times[5]]);
        }
    }});
    const memory = instance.exports.memory as WebAssembly.Memory;
    (instance.exports.run as Function)(bytes.length,header.length,warmup,rounds);
    const rows = trials.slice(warmup);
    console.table(Object.fromEntries(['inputJS','evalJS','outputJS','totalJS','transfer','prost','build','eval','output','total','input','speedup'].map((name,i)=>{
        const sorted = rows.map(r=>r[i]).sort((a,b)=>a-b);
        return [name,[.25,.5,.75].map(q=>+sorted[Math.floor(q*sorted.length)].toFixed(4))];
    })));
}
