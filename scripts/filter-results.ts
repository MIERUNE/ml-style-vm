// Generate the expected results independently of the Rust evaluator.
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {resolve} from 'node:path';

const dir = resolve(process.argv[2]);
const version = JSON.parse(readFileSync(resolve(dir, 'package.json'), 'utf8')).version;
const {featureFilter} = createRequire(import.meta.url)(dir);
const properties = [{}, ...[null, false, true, 0, 1, 2, '1', 'road', 'rail'].map(x => ({x}))];
const zooms = [7.999999999999999, 8, 14.5];
const filters: unknown[][] = [
    ['has', 'x'], ['!has', 'x'],
    ['in', 'x', false, 1, 'rail'], ['!in', 'x', false, 1, 'rail'],
    ['==', ['get', 'x'], null],
    ['all', ['has', 'x'], ['!=', ['get', 'x'], null]],
    ['none', ['==', 'x', 'rail'], ['==', 'x', 1]],
    ['match', ['get', 'x'], ['road', 'rail'], true, false],
];
for (const value of [false, 1, '1', 'road']) {
    for (const op of ['==', '!=', '<', '<=', '>', '>=']) filters.push([op, 'x', value]);
}
for (const value of [false, 1, '1', 'road', null]) {
    const eq = ['==', ['get', 'x'], value];
    filters.push(['step', ['zoom'], ['has', 'x'], 8, eq, 14, ['!', eq]]);
    filters.push(['any', ['<', ['zoom'], 8], eq]);
}
const cases = filters.map(input => {
    const {filter} = featureFilter(input, 'layers[0].filter');
    const expected = zooms.map(zoom => properties.map(properties =>
        filter({zoom}, {type: 1, properties}) ? '1' : '0').join(''));
    return JSON.stringify({input, expected});
});
console.log(`{
  "version": "${version}",
  "properties": ${JSON.stringify(properties)},
  "zooms": ${JSON.stringify(zooms)},
  "cases": [
    ${cases.join(',\n    ')}
  ]
}`);
