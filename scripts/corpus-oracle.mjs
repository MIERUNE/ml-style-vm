// Run MapLibre Style Spec JS validation and expression evaluation over a
// directory of MapLibre GL JS `style.json` fixtures for differential comparison
// against `ml-style-vm` (`tests/upstream_corpus.rs`).
//
// Usage: node scripts/corpus-oracle.mjs PATH_TO_STYLE_SPEC PATH_TO_STYLES_DIR
// ML_GL_JS_ROOT optionally points to the pinned GL JS source tree.
import {readdirSync, readFileSync, statSync} from 'node:fs';
import {createRequire} from 'node:module';
import {join, relative, resolve} from 'node:path';

const specDir = resolve(process.argv[2]);
const require = createRequire(import.meta.url);
const pin = require('../reference/style-spec.json').version;
const pkg = require(join(specDir, 'package.json'));
if (pkg.name !== '@maplibre/maplibre-gl-style-spec' || pkg.version !== pin) {
    throw new Error(`Expected @maplibre/maplibre-gl-style-spec@${pin}, found ${pkg.name}@${pkg.version}`);
}
const {Color, derefLayers, expression, featureFilter, groupByLayout, isExpression, latest, validateStyleMin} = require(specDir);
const glRoot = process.env.ML_GL_JS_ROOT;
if (glRoot === '') throw new Error('ML_GL_JS_ROOT must not be empty');
const resolveTokens = glRoot ? require(resolve(glRoot, 'src/util/resolve_tokens.ts')).resolveTokens : undefined;
if (glRoot && typeof resolveTokens !== 'function') throw new Error('Missing GL JS resolveTokens export');

function collect(dir, out = []) {
    for (const name of readdirSync(dir).sort()) {
        const p = join(dir, name);
        if (statSync(p).isDirectory()) collect(p, out);
        else if (name === 'style.json') out.push(p);
    }
    return out;
}

const features = [
    {type: 1, id: 1, properties: {class: 'primary', name: 'A', rank: 2, color: '#ff0000', num: 1.5, flag: true}},
    {type: 2, id: 'two', properties: {class: 'secondary', name: '', rank: 0, num: -3, flag: false}},
    {type: 3, properties: {}},
    {type: 1, id: 9007199254740993, properties: {class: null, name: 'Ä ö', rank: -0, num: '1.5', color: 'rgba(255,0,0,0.5)', flag: 'false', big: 1e21}},
];
const featureState = {hover: true, color: '#00ff00', opacity: 0.5};
const canonical = {z: 10, x: 512, y: 384};
const availableImages = ['icon-a', 'dot'];

// JSON drops the sign of zero; keep it, along with non-finite numbers, as strings.
function num(v) {
    if (Object.is(v, -0)) return '-0';
    return Number.isFinite(v) ? v : String(v);
}

// The expression result before default substitution: a value, `null` (also for
// `undefined`), or `{__error: true}` for a runtime error.
function rawResult(norm, z, feat, spec) {
    if (typeof norm.evaluateWithoutErrorHandling !== 'function') {
        return serializeValue(norm.evaluate({zoom: z}, feat, featureState, canonical, availableImages), spec);
    }
    let val;
    try {
        val = norm.evaluateWithoutErrorHandling({zoom: z}, feat, featureState, canonical, availableImages);
    } catch {
        return {__error: true};
    }
    return val === null || val === undefined ? null : serializeValue(val, spec);
}

function serializeColor(c) {
    return {__type: 'color', rgba: [c.r, c.g, c.b, c.a]};
}

function serializeValue(v, spec) {
    if (v === null || v === undefined) {
        if (spec && 'default' in spec) {
            return serializeValue(spec.default, spec);
        }
        return null;
    }
    if (spec?.type === 'color' && typeof v === 'string') {
        const parsed = Color.parse(v);
        if (parsed) return serializeColor(parsed);
    }
    if (spec?.type === 'colorArray') {
        const arr = v && typeof v === 'object' && Array.isArray(v.values) ? v.values : Array.isArray(v) ? v : [v];
        return {
            __type: 'colorArray',
            values: arr.map(x => {
                if (typeof x === 'string') {
                    const p = Color.parse(x);
                    return p ? serializeColor(p) : x;
                }
                return serializeValue(x, {type: 'color'});
            }),
        };
    }
    if (spec?.type === 'numberArray') {
        const arr = v && typeof v === 'object' && Array.isArray(v.values) ? v.values : Array.isArray(v) ? v : [v];
        return {__type: 'numberArray', values: arr.map(num)};
    }
    if (spec?.type === 'padding') {
        if (typeof v === 'number') return {__type: 'padding', values: [v, v, v, v]};
        if (Array.isArray(v)) {
            if (v.length === 1) return {__type: 'padding', values: [v[0], v[0], v[0], v[0]]};
            if (v.length === 2) return {__type: 'padding', values: [v[0], v[1], v[0], v[1]]};
            if (v.length === 3) return {__type: 'padding', values: [v[0], v[1], v[2], v[1]]};
            return {__type: 'padding', values: v.slice(0, 4)};
        }
    }
    if (spec?.type === 'formatted' && typeof v === 'string') {
        return {
            __type: 'formatted',
            sections: [{text: v, image: null, scale: null, fontStack: null, textColor: null}],
        };
    }
    if (spec?.type === 'resolvedImage' && typeof v === 'string') {
        return {__type: 'resolvedImage', name: v, available: availableImages.includes(v)};
    }
    if (spec?.type === 'variableAnchorOffsetCollection' && Array.isArray(v)) {
        return {__type: 'variableAnchorOffsetCollection', values: v.map(x => serializeValue(x))};
    }
    if (typeof v === 'boolean' || typeof v === 'string') return v;
    if (typeof v === 'number') return num(v);
    if (Array.isArray(v)) return v.map(x => serializeValue(x));
    if (typeof v === 'object') {
        if ('r' in v && 'g' in v && 'b' in v && 'a' in v && typeof v.r === 'number') {
            return serializeColor(v);
        }
        if ('sections' in v && Array.isArray(v.sections)) {
            return {
                __type: 'formatted',
                sections: v.sections.map(s => ({
                    text: s.text,
                    image: s.image ? s.image.name : null,
                    scale: s.scale ?? null,
                    fontStack: s.fontStack ?? null,
                    textColor: s.textColor ? serializeColor(s.textColor) : null,
                })),
            };
        }
        if ('name' in v && 'available' in v) {
            return {__type: 'resolvedImage', name: v.name, available: !!v.available};
        }
        if ('values' in v && Array.isArray(v.values)) {
            if (spec?.type === 'variableAnchorOffsetCollection') {
                return {__type: 'variableAnchorOffsetCollection', values: v.values.map(x => serializeValue(x))};
            }
            return {__type: 'padding', values: v.values};
        }
        const out = {};
        for (const k of Object.keys(v).sort()) out[k] = serializeValue(v[k]);
        return out;
    }
    return String(v);
}

// Suppress noisy runtime-fallback warnings from Style Spec JS during bulk evaluation.
const origWarn = console.warn;
console.warn = () => {};

function evaluateStyle(doc, zooms) {
    const validationErrors = validateStyleMin(doc, latest).map(e => e.message);
    const globalState = {};
    if (doc.state && typeof doc.state === 'object') {
        for (const [k, def] of Object.entries(doc.state)) {
            if (def && typeof def === 'object' && 'default' in def) globalState[k] = def.default;
        }
    }
    const entries = [];
    if (Array.isArray(doc.layers)) {
        for (let li = 0; li < doc.layers.length; li++) {
            const layer = doc.layers[li];
            if (!layer || typeof layer !== 'object') continue;
            const ltype = layer.type;
            if (layer.filter !== undefined && layer.filter !== null) {
                const f = featureFilter(layer.filter, `layers[${li}].filter`, globalState);
                const results = [];
                for (const z of zooms) {
                    for (const feat of features) {
                        results.push(!!f.filter({zoom: z}, feat, canonical));
                    }
                }
                entries.push({li, kind: 'filter', results});
            }
            for (const section of ['layout', 'paint']) {
                const props = layer[section];
                if (!props || typeof props !== 'object') continue;
                const specGroup = latest[`${section}_${ltype}`];
                if (!specGroup) continue;
                for (const [name, raw] of Object.entries(props)) {
                    const spec = specGroup[name];
                    if (!spec || raw === null || raw === undefined) continue;
                    const norm = expression.normalizePropertyExpression(raw, name, spec, globalState);
                    const results = [];
                    const rawResults = [];
                    // SymbolStyleLayer.getValueAndResolveTokens expands literal and camera
                    // strings only. Let GL JS itself interpret braces and feature values.
                    const symbol = ltype === 'symbol' && section === 'layout' && (name === 'text-field' || name === 'icon-image');
                    const expand = symbol && !isExpression(raw) && (norm.kind === 'constant' || norm.kind === 'camera');
                    const resolved = resolveTokens && expand ? [] : undefined;
                    for (const z of zooms) {
                        for (const feat of features) {
                            const val = norm.evaluate({zoom: z}, feat, featureState, canonical, availableImages);
                            results.push(serializeValue(val, spec));
                            rawResults.push(rawResult(norm, z, feat, spec));
                            if (resolved) resolved.push(val ? resolveTokens(feat.properties, val) : val);
                        }
                    }
                    entries.push({li, kind: section, name, results, raw: rawResults, resolved});
                }
            }
        }
    }
    const layers = Array.isArray(doc.layers) ? doc.layers : [];
    const groups = groupByLayout(derefLayers(layers)).map(group => group.map(layer => layer.id));
    return {valid: validationErrors.length === 0, errors: validationErrors, groups, entries};
}

if (process.argv[3] === '--symbol-fixture') {
    if (!resolveTokens) throw new Error('Set ML_GL_JS_ROOT to regenerate the symbol fixture');
    // Cover both branches of symbol substitution in one mixed layout/paint row.
    const style = {
        version: 8,
        sources: {s: {type: 'vector', tiles: ['https://example.org/{z}/{x}/{y}.pbf']}},
        layers: [
            {
                id: 'labels', type: 'symbol', source: 's', 'source-layer': 'places',
                layout: {
                    'text-field': '{{name}}/{class}/{rank}/{flag}/{missing}',
                    'icon-image': ['literal', 'pin-{name}'],
                },
                paint: {'text-opacity': ['case', ['boolean', ['feature-state', 'hover'], false], ['case', ['has', 'rank'], 0.75, 0.25], 0]},
            },
            {id: 'shared', ref: 'labels'},
        ],
    };
    const {groups, entries} = evaluateStyle(style, [0]);
    const columns = entries.map(({kind, name, results, resolved}) => ({kind, name, results, resolved}));
    const rows = columns.map(c => JSON.stringify(c)).join(',\n    ');
    console.log(`{\n  "style": ${JSON.stringify(style)},\n  "groups": ${JSON.stringify(groups)},\n  "columns": [\n    ${rows}\n  ]\n}`);
} else {
    const stylesRoot = resolve(process.argv[3]);
    for (const file of collect(stylesRoot)) {
        const rel = relative(stylesRoot, file).replaceAll('\\', '/');
        const raw = readFileSync(file, 'utf8');
        let doc;
        try {
            doc = JSON.parse(raw);
        } catch {
            continue;
        }
        const row = evaluateStyle(doc, [0, 2.5, 5, 10, 13.75, 14, 22]);
        process.stdout.write(JSON.stringify({file: rel, ...row}) + '\n');
    }
}
console.warn = origWarn;
