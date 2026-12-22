// Persistent JSON-Lines expression oracle backed by @maplibre/maplibre-gl-style-spec.
// Used by tests/expression_properties.rs when ML_STYLE_SPEC is set.
//
// Usage: node scripts/expression-oracle.mjs <path-to-maplibre-gl-style-spec>
// Stdin: one JSON request per line:
//   { "expression": <json>, "spec": <StylePropertySpecification>, "globalState": <obj|null>,
//     "cases": [{ "zoom": <num>, "feature": <Feature>, "featureState": <obj>, "availableImages": [<str>] }] }
// Stdout: one JSON response per line with lossless value/error tags (NaN, -0, ±Inf, undefined,
//   Color, Formatted, ResolvedImage, Padding, ProjectionDefinition, ParseError, RuntimeError, Exception).
import {resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {pathToFileURL} from 'node:url';

const pkg = process.argv[2];
if (!pkg) {
    console.error('usage: node scripts/expression-oracle.mjs <path-to-maplibre-gl-style-spec>');
    process.exit(2);
}

const mod = await import(pathToFileURL(resolve(pkg, 'dist/index.mjs')).href);
const {
    createExpression,
    Color,
    Formatted,
    ResolvedImage,
    Padding,
    ProjectionDefinition,
} = mod;

function encodeNumber(v) {
    if (Number.isNaN(v)) return {t: 'nan'};
    if (v === Infinity) return {t: 'inf'};
    if (v === -Infinity) return {t: '-inf'};
    if (Object.is(v, -0)) return {t: '-0'};
    return {t: 'num', v};
}

function encodeValue(v) {
    if (v === null) return {t: 'null'};
    if (v === undefined) return {t: 'undefined'};
    if (typeof v === 'boolean') return {t: 'bool', v};
    if (typeof v === 'number') return encodeNumber(v);
    if (typeof v === 'string') return {t: 'str', v};
    if (v instanceof Color) {
        return {t: 'color', r: encodeNumber(v.r), g: encodeNumber(v.g), b: encodeNumber(v.b), a: encodeNumber(v.a)};
    }
    if (v instanceof Formatted) {
        return {
            t: 'formatted',
            sections: v.sections.map(s => ({
                text: s.text,
                image: s.image ? {name: s.image.name, available: s.image.available} : null,
                scale: s.scale === null || s.scale === undefined ? null : encodeNumber(s.scale),
                fontStack: s.fontStack ?? null,
                textColor: s.textColor ? encodeValue(s.textColor) : null,
                verticalAlign: s.verticalAlign ?? null,
            })),
        };
    }
    if (v instanceof ResolvedImage) {
        return {t: 'image', name: v.name, available: v.available};
    }
    if (v instanceof Padding) {
        return {t: 'padding', v: v.values.map(encodeNumber)};
    }
    if (v instanceof ProjectionDefinition) {
        return {t: 'projection', from: v.from, to: v.to, transition: encodeNumber(v.transition)};
    }
    if (Array.isArray(v)) {
        return {t: 'array', v: v.map(encodeValue)};
    }
    if (typeof v === 'object') {
        return {t: 'object', entries: Object.entries(v).map(([k, val]) => [k, encodeValue(val)])};
    }
    return {t: 'other', v: String(v)};
}

function decodeInput(v) {
    if (v === null || typeof v !== 'object') return v;
    if (Array.isArray(v)) return v.map(decodeInput);
    if (v.__special === 'nan') return NaN;
    if (v.__special === 'inf') return Infinity;
    if (v.__special === '-inf') return -Infinity;
    if (v.__special === '-0') return -0;
    const out = {};
    for (const [k, val] of Object.entries(v)) {
        out[k] = decodeInput(val);
    }
    return out;
}

function handleRequest(req) {
    const spec = req.spec ?? {};
    const globalState = req.globalState ? decodeInput(req.globalState) : undefined;
    let parsed;
    try {
        parsed = createExpression(req.expression, 'test', spec, globalState);
    } catch (e) {
        return {
            status: 'parse_exception',
            name: e?.name ?? 'Error',
            message: String(e?.message ?? e),
        };
    }
    if (parsed.result !== 'success') {
        return {
            status: 'parse_error',
            errors: parsed.value.map(e => ({key: e.key ?? '', message: e.message ?? String(e)})),
        };
    }
    const expr = parsed.value;
    const results = [];
    for (const c of req.cases) {
        const globals = {zoom: decodeInput(c.zoom)};
        const feature = c.feature ? decodeInput(c.feature) : {type: 1, properties: {}};
        const featureState = c.featureState ? decodeInput(c.featureState) : undefined;
        const availableImages = c.availableImages ?? [];
        try {
            const val = expr.evaluateWithoutErrorHandling(globals, feature, featureState, undefined, availableImages);
            results.push({ok: encodeValue(val)});
        } catch (e) {
            if (e?.name === 'RuntimeError') {
                results.push({runtime_error: String(e.message ?? e)});
            } else {
                results.push({exception: {name: e?.name ?? 'Error', message: String(e?.message ?? e)}});
            }
        }
    }
    return {status: 'ok', results};
}

const rl = createInterface({input: process.stdin, crlfDelay: Infinity});
rl.on('line', line => {
    if (!line.trim()) return;
    const req = JSON.parse(line);
    process.stdout.write(JSON.stringify(handleRequest(req)) + '\n');
});
