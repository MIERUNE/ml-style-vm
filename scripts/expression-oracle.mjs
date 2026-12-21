// Expression oracle for tests/expression_differential.rs: one JSON request per input line,
// one JSON response per output line, so a single process serves many generated cases.
//
// Request:  {"expr": <expression>, "spec": <property spec or null>, "globalState": {...}, "contexts": [
//              {"zoom": 5, "feature": {"type": 1, "id": 1, "properties": {...}}, "featureState": {...}}]}
// Response: {"compiled": true, "results": [<sample>...]} or {"compiled": false}
// A sample is a value, null (also for undefined), or {"__error": true} for a runtime error.
// Colors are {"__type": "color", "rgba": [premultiplied r, g, b, a]}; numbers that JSON cannot
// carry (-0, NaN, ±Infinity) are strings.
//
// Usage: node scripts/expression-oracle.mjs PATH_TO_STYLE_SPEC
import {createRequire} from 'node:module';
import {resolve} from 'node:path';
import {createInterface} from 'node:readline';

const {expression} = createRequire(import.meta.url)(resolve(process.argv[2]));
const canonical = {z: 10, x: 512, y: 384};

function num(v) {
    if (Object.is(v, -0)) return '-0';
    return Number.isFinite(v) ? v : String(v);
}

function serialize(v) {
    if (v === null || v === undefined) return null;
    if (typeof v === 'number') return num(v);
    if (typeof v === 'boolean' || typeof v === 'string') return v;
    if (Array.isArray(v)) return v.map(serialize);
    if (typeof v === 'object') {
        if ('r' in v && 'g' in v && 'b' in v && 'a' in v && typeof v.r === 'number') {
            return {__type: 'color', rgba: [v.r, v.g, v.b, v.a].map(num)};
        }
        if ('sections' in v && Array.isArray(v.sections)) {
            return {__type: 'formatted', text: v.sections.map(s => s.text).join('')};
        }
        if ('name' in v && 'available' in v) return {__type: 'resolvedImage', name: v.name};
        if ('values' in v && Array.isArray(v.values)) return {__type: 'array', values: v.values.map(serialize)};
        const out = {};
        for (const k of Object.keys(v).sort()) out[k] = serialize(v[k]);
        return out;
    }
    return String(v);
}

console.warn = () => {};
for await (const line of createInterface({input: process.stdin})) {
    if (!line) continue;
    const req = JSON.parse(line);
    let res;
    let parsed;
    try {
        parsed = expression.createExpression(req.expr, 'expression', req.spec ?? null, req.globalState);
    } catch {
        parsed = {result: 'error'};
    }
    if (parsed.result !== 'success') {
        res = {compiled: false};
    } else {
        const results = req.contexts.map(c => {
            try {
                const v = parsed.value.evaluateWithoutErrorHandling(
                    {zoom: c.zoom}, c.feature, c.featureState ?? {}, canonical, [],
                );
                return serialize(v);
            } catch {
                return {__error: true};
            }
        });
        res = {compiled: true, results};
    }
    process.stdout.write(JSON.stringify(res) + '\n');
}
