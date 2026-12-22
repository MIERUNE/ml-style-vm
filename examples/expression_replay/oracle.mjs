// Persistent JSON-Lines expression oracle backed by @maplibre/maplibre-gl-style-spec.
// Counterpart of examples/expression_replay/wire.rs.
//
// Usage: node examples/expression_replay/oracle.mjs <path-to-maplibre-gl-style-spec>
// Stdin: one JSON request per line:
//   { "expression": <json>, "spec": <StylePropertySpecification>, "globalState": <obj|null>,
//     "cases": [{ "zoom": <num>, "feature": <Feature>, "featureState": <obj>, "availableImages": [<str>] }] }
//   An optional "mode" selects how "expression" is compiled (see wire.rs):
//   "filter" uses featureFilter. "function" validates a one-layer style and uses
//   normalizePropertyExpression for "layerType" and "property" ("paint.<name>" or
//   "layout.<name>"). "function-convert" uses createPropertyExpression(convertFunction(...)).
// Stdout: one JSON response per line with value/error tags (NaN, -0, ±Inf, undefined,
//   Color, Formatted, ResolvedImage, Padding, ProjectionDefinition, ParseError, RuntimeError, Exception).
import {evaluateStyle} from './style.mjs';
import {resolve} from 'node:path';
import {createInterface} from 'node:readline';
import {pathToFileURL} from 'node:url';

const pkg = process.argv[2];
if (!pkg) {
    console.error('usage: node examples/expression_replay/oracle.mjs <path-to-maplibre-gl-style-spec>');
    process.exit(2);
}

const mod = await import(pathToFileURL(resolve(pkg, 'dist/index.mjs')).href);
const {
    createExpression,
    createPropertyExpression,
    convertFunction,
    featureFilter,
    isFunction,
    latest,
    normalizePropertyExpression,
    validateStyleMin,
    Color,
    Formatted,
    ResolvedImage,
    Padding,
    ProjectionDefinition,
    ColorArray,
    NumberArray,
    VariableAnchorOffsetCollection,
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
    // `["get", "constructor"]` reaches Object.prototype in Style Spec JS 27.6.0.
    if (typeof v === 'function') return {t: 'function', name: v.name};
    if (typeof v === 'boolean') return {t: 'bool', v};
    if (typeof v === 'number') return encodeNumber(v);
    if (typeof v === 'string') {
        // A JS slice can split a surrogate pair. Rust JSON strings only contain Unicode scalars.
        if (!v.isWellFormed()) return {t: 'utf16', units: Array.from({length: v.length}, (_, i) => v.charCodeAt(i))};
        return {t: 'str', v};
    }
    if (v instanceof Color) {
        return {t: 'color', r: encodeNumber(v.r), g: encodeNumber(v.g), b: encodeNumber(v.b),
            a: encodeNumber(v.a), rgba: v.rgb.map(encodeNumber)};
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
    if (v instanceof NumberArray) return {t: 'numberArray', v: v.values.map(encodeNumber)};
    if (v instanceof ColorArray) return {t: 'colorArray', v: v.values.map(encodeValue)};
    if (v instanceof VariableAnchorOffsetCollection) return {t: 'anchors', v: v.values.map(encodeValue)};
    if (v instanceof ProjectionDefinition) {
        return {t: 'projection', from: v.from, to: v.to, transition: encodeNumber(v.transition)};
    }
    if (Array.isArray(v)) {
        return {t: 'array', v: v.map(encodeValue)};
    }
    if (typeof v === 'object') {
        return {t: 'object', entries: Object.entries(v).map(([k, val]) => [k, encodeValue(val)])};
    }
    return {t: 'unsupported'};
}

function decodeInput(v) {
    if (v === null || typeof v !== 'object') return v;
    if (Array.isArray(v)) return v.map(decodeInput);
    if (Object.keys(v).length === 1) {
        if (v.__special === 'nan') return NaN;
        if (v.__special === 'inf') return Infinity;
        if (v.__special === '-inf') return -Infinity;
        if (v.__special === '-0') return -0;
    }
    return Object.fromEntries(Object.entries(v).map(([k, val]) => [k, decodeInput(val)]));
}

function dictionary(input) {
    const obj = decodeInput(input ?? {});
    if (!obj || typeof obj !== 'object' || Array.isArray(obj)) throw Error('Expected an object');
    return obj;
}

// Legacy functions and filters warn on stderr before returning a default.
console.warn = () => {};

function propertyPath(req) {
    const [section, name, ...rest] = typeof req.property === 'string' ? req.property.split('.') : [];
    if (typeof req.layerType !== 'string' || !['paint', 'layout'].includes(section) || !name || rest.length) {
        throw Error('Expected layerType and a property named paint.<name> or layout.<name>');
    }
    const spec = latest[`${section}_${req.layerType}`]?.[name];
    if (!spec) throw Error('Unknown property for this layer type');
    return {section, name, spec, rootKey: `layers[0].${section}.${name}`};
}

const exception = e => ({status: 'parse_exception', name: e?.name ?? 'Error', message: String(e?.message ?? e)});
const parseErrors = errors => ({
    status: 'parse_error',
    errors: errors.map(e => ({key: e.key ?? '', message: e.message ?? String(e)})),
});

// A plain Error thrown while compiling reports invalid input, like a parse error.
// Other exceptions (TypeError, RangeError, ...) are reported separately.
function rejected(e) {
    return e?.constructor === Error ? parseErrors([{message: String(e.message)}]) : exception(e);
}

// GL JS validates a style before use. Errors at this property reject it.
function validateProperty(req) {
    const {section, name, rootKey} = propertyPath(req);
    // Keep in sync with wire.rs. line-gradient requires a GeoJSON source with line metrics.
    const source = req.layerType === 'raster'
        ? {type: 'raster'}
        : {type: 'geojson', data: {type: 'FeatureCollection', features: []}, lineMetrics: true};
    const style = {version: 8, sources: {s: source}, layers: [{
        id: 'l', type: req.layerType, source: 's', [section]: {[name]: req.expression},
    }]};
    const errors = [];
    for (const e of validateStyleMin(style, latest)) {
        const message = String(e.message);
        if (!message.startsWith(rootKey) || /^[\w-]/.test(message.slice(rootKey.length))) {
            throw Error(`Unexpected validation error outside the property: ${message}`);
        }
        errors.push({key: message.slice(0, message.indexOf(':')), message});
    }
    return errors.length ? parseErrors(errors) : null;
}

// Return an object with evaluate(globals, feature, featureState, availableImages) or a status.
function compile(req, globalState) {
    switch (req.mode ?? 'expression') {
    case 'expression': {
        const spec = req.spec ?? {};
        if (typeof spec !== 'object' || Array.isArray(spec)) throw Error('Expected a property specification');
        let parsed;
        try {
            parsed = createExpression(req.expression, 'test', spec, globalState);
        } catch (e) {
            return exception(e);
        }
        if (parsed.result !== 'success') return parseErrors(parsed.value);
        const expr = parsed.value;
        return {evaluate: (g, f, fs, images) => expr.evaluateWithoutErrorHandling(g, f, fs, undefined, images)};
    }
    case 'filter': {
        // featureFilter throws a plain Error listing parse errors (feature_filter/index.ts).
        let compiled;
        try {
            compiled = featureFilter(req.expression, 'filter', globalState);
        } catch (e) {
            return rejected(e);
        }
        return {evaluate: (g, f) => compiled.filter(g, f)};
    }
    case 'function': {
        const {spec, rootKey} = propertyPath(req);
        const invalid = validateProperty(req);
        if (invalid) return invalid;
        let value;
        try {
            value = normalizePropertyExpression(req.expression, rootKey, spec, globalState);
        } catch (e) {
            return rejected(e);
        }
        return {evaluate: (g, f, fs, images) => value.evaluate(g, f, fs, undefined, images)};
    }
    case 'function-convert': {
        const {spec, rootKey} = propertyPath(req);
        // convertFunction assumes valid input, as in the style migration.
        const invalid = validateProperty(req);
        if (invalid) return invalid;
        let parsed;
        try {
            const input = isFunction(req.expression) ? convertFunction(req.expression, spec) : req.expression;
            parsed = createPropertyExpression(input, rootKey, spec, globalState);
        } catch (e) {
            return rejected(e);
        }
        if (parsed.result !== 'success') return parseErrors(parsed.value);
        const expr = parsed.value;
        return {evaluate: (g, f, fs, images) => expr.evaluateWithoutErrorHandling(g, f, fs, undefined, images)};
    }
    default:
        throw Error('Unknown mode');
    }
}

function context(c) {
    if (!c || typeof c !== 'object' || Array.isArray(c)) throw Error('Expected a case object');
    const globals = {zoom: c.zoom === undefined ? 0 : decodeInput(c.zoom)};
    if (typeof globals.zoom !== 'number') throw Error('Expected a numeric zoom');
    const f = c.feature ?? {};
    if (typeof f !== 'object' || Array.isArray(f)) throw Error('Expected a feature object');
    const feature = {type: f.type === undefined ? 1 : f.type, properties: dictionary(f.properties)};
    if (![1, 2, 3].includes(feature.type)) throw Error('Expected MVT geometry type 1, 2 or 3');
    if (Object.hasOwn(f, 'id')) feature.id = decodeInput(f.id);
    const featureState = dictionary(c.featureState);
    const availableImages = c.availableImages === undefined ? [] : c.availableImages;
    if (!Array.isArray(availableImages) || !availableImages.every(name => typeof name === 'string')) {
        throw Error('Expected image names');
    }
    return {globals, feature, featureState, availableImages};
}

function handleRequest(req) {
    if (Object.hasOwn(req, 'style')) return evaluateStyle(req, mod, context, encodeValue);
    if (!Object.hasOwn(req, 'expression') || !Array.isArray(req.cases) || !req.cases.length) {
        throw Error('Expected expression and a non-empty cases array');
    }
    const globalState = req.globalState == null ? undefined : dictionary(req.globalState);
    const expr = compile(req, globalState);
    if (expr.status) return expr;
    const results = [];
    for (const c of req.cases) {
        const {globals, feature, featureState, availableImages} = context(c);
        let val;
        try {
            val = expr.evaluate(globals, feature, featureState, availableImages);
        } catch (e) {
            if (e?.name === 'RuntimeError') {
                results.push({runtime_error: String(e.message ?? e), path: e.path ?? ''});
            } else {
                results.push({exception: {name: e?.name ?? 'Error', message: String(e?.message ?? e)}});
            }
            continue;
        }
        // Encoder failures are protocol errors, not exceptions thrown by the evaluator.
        results.push({ok: encodeValue(val)});
    }
    return {status: 'ok', results};
}

const rl = createInterface({input: process.stdin, crlfDelay: Infinity});
for await (const line of rl) {
    if (!line.trim()) continue;
    let response;
    try {
        const row = JSON.parse(line);
        response = handleRequest(row.input ?? row);
    } catch (e) {
        response = {status: 'input_error', message: String(e.message ?? e)};
    }
    process.stdout.write(JSON.stringify(response) + '\n');
}
