// Regenerate with a local @maplibre/maplibre-gl-style-spec installation.
// Usage: node scripts/migrate-oracle.mjs PATH_TO_STYLE_SPEC > tests/compatibility/migrate.json
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {resolve} from 'node:path';

const dir = resolve(process.argv[2]);
const version = JSON.parse(readFileSync(resolve(dir, 'package.json'), 'utf8')).version;
const {featureFilter, normalizePropertyExpression, latest} = createRequire(import.meta.url)(dir);

const filterFeatures = [
    {type: 1, properties: {}},
    {type: 1, id: 7, properties: {class: 'stream', rank: 2, flag: true}},
    {type: 2, properties: {class: 'canal', rank: 0, flag: false}},
    {type: 2, properties: {class: 'road', rank: -1, extra: null}},
    {type: 3, properties: {class: null, rank: '2'}},
    {type: 3, properties: {class: ['stream'], rank: {v: 2}}},
    {type: 2, id: 3, properties: {class: 2, rank: 10}},
];

const legacyFilters = [
    ['in', 'class', 'stream', 'canal'],
    ['!in', 'class', 'stream', 'canal'],
    ['in', 'class', 'road', 2, true],
    ['==', 'class', 'stream'],
    ['!=', 'class', 'stream'],
    ['==', 'extra', null],
    ['!=', 'extra', null],
    ['<', 'rank', 2],
    ['<=', 'rank', 2],
    ['>', 'rank', 0],
    ['>=', 'rank', 2],
    ['<', 'class', 's'],
    ['has', 'class'],
    ['!has', 'class'],
    ['has', '$id'],
    ['!has', '$id'],
    ['==', '$id', 7],
    ['!=', '$id', 7],
    ['==', '$type', 'LineString'],
    ['in', '$type', 'Point', 'LineString'],
    ['all', ['==', '$type', 'LineString'], ['in', 'class', 'stream', 'canal']],
    ['any', ['>', 'rank', 1], ['==', '$type', 'Point']],
    ['none', ['in', 'class', 'stream', 'canal'], ['has', '$id']],
    ['all', ['!in', 'rank', 0, 2], ['!has', 'extra'], ['!=', '$id', 7]],
];

const filters = legacyFilters.map((filter, i) => {
    const compiled = featureFilter(filter, `layers[${i}].filter`);
    const outputs = filterFeatures.map(f => Boolean(compiled.filter({zoom: 12}, f)));
    return {filter, outputs};
});

const propFeatures = [
    {type: 2, properties: {}},
    {type: 2, properties: {k: 'road'}},
    {type: 2, properties: {k: 'water'}},
    {type: 2, properties: {k: 0}},
    {type: 2, properties: {k: 2.5}},
    {type: 2, properties: {k: 10}},
    {type: 2, properties: {k: true}},
    {type: 2, properties: {k: false}},
    {type: 2, properties: {k: null}},
];
const zooms = [0, 2, 5.5, 9, 14];

const legacyFunctions = [
    {layerType: 'line', section: 'paint', property: 'line-width', value: {base: 1.5, stops: [[1, 0], [8, 6], [14, 12]]}},
    {layerType: 'line', section: 'paint', property: 'line-width', value: {type: 'interval', stops: [[2, 7], [9, 4]]}},
    {layerType: 'line', section: 'paint', property: 'line-width', value: {type: 'identity', property: 'k'}},
    {layerType: 'line', section: 'paint', property: 'line-width', value: {type: 'categorical', property: 'k', stops: [['road', 4], ['water', 3]], default: 2}},
    {layerType: 'line', section: 'paint', property: 'line-width', value: {type: 'categorical', property: 'k', stops: [[true, 4], [false, 3]]}},
    {layerType: 'line', section: 'paint', property: 'line-width', value: {property: 'k', stops: [[0, 3], [5, 7]]}},
    {layerType: 'line', section: 'paint', property: 'line-width', value: {property: 'k', stops: [[{zoom: 2, value: 0}, 1], [{zoom: 2, value: 10}, 5], [{zoom: 12, value: 0}, 2], [{zoom: 12, value: 10}, 10]]}},
    {layerType: 'line', section: 'paint', property: 'line-width', value: {property: 'k', base: 1.2, stops: [[{zoom: 2, value: 0}, 1], [{zoom: 2, value: 10}, 5], [{zoom: 12, value: 0}, 2], [{zoom: 12, value: 10}, 10]]}},
    {layerType: 'line', section: 'paint', property: 'line-color', value: {stops: [[0, '#ff0000'], [10, '#0000ff']]}},
    {layerType: 'line', section: 'paint', property: 'line-color', value: {type: 'categorical', property: 'k', stops: [['road', '#112233'], ['water', '#445566']], default: '#778899'}},
    {layerType: 'symbol', section: 'layout', property: 'text-size', value: {base: 1.2, stops: [[4, 10], [14, 20]]}},
];

const functions = legacyFunctions.map((entry, i) => {
    const spec = latest[`${entry.section}_${entry.layerType}`][entry.property];
    const expr = normalizePropertyExpression(entry.value, `layers[${i}].${entry.section}.${entry.property}`, spec);
    const outputs = zooms.map(zoom =>
        propFeatures.map(f => {
            const v = expr.evaluate({zoom}, f);
            return v && typeof v === 'object' && 'r' in v && 'a' in v ? [v.r, v.g, v.b, v.a] : v;
        }),
    );
    return {...entry, outputs};
});

console.log(
    `{\n  "version": ${JSON.stringify(version)},\n  "filter_features": ${JSON.stringify(filterFeatures)},\n  "filters": [\n    ${filters.map(x => JSON.stringify(x)).join(',\n    ')}\n  ],\n  "zooms": ${JSON.stringify(zooms)},\n  "prop_features": ${JSON.stringify(propFeatures)},\n  "functions": [\n    ${functions.map(x => JSON.stringify(x)).join(',\n    ')}\n  ]\n}`,
);
