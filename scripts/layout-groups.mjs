// Regenerate with a local @maplibre/maplibre-gl-style-spec installation.
// Usage: node scripts/layout-groups.mjs PATH_TO_STYLE_SPEC > tests/compatibility/layout-groups.json
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {resolve} from 'node:path';

const dir = resolve(process.argv[2]);
const version = JSON.parse(readFileSync(resolve(dir, 'package.json'), 'utf8')).version;
const {derefLayers, groupByLayout} = createRequire(import.meta.url)(dir);

const cases = [
    {
        name: 'same_layout_and_filter_share_group',
        layers: [
            {id: 'a', type: 'line', source: 's', 'source-layer': 'roads', filter: ['==', 'class', 'road'], layout: {'line-cap': 'round'}, paint: {'line-color': 'red'}},
            {id: 'b', type: 'line', source: 's', 'source-layer': 'roads', filter: ['==', 'class', 'road'], layout: {'line-cap': 'round'}, paint: {'line-color': 'blue'}},
        ],
    },
    {
        name: 'ref_inherits_layout_filter_and_zoom_bounds',
        layers: [
            {id: 'parent', type: 'line', source: 's', 'source-layer': 'roads', minzoom: 5, maxzoom: 14, filter: ['==', 'class', 'primary'], layout: {'line-join': 'round'}, paint: {'line-width': 4}},
            {id: 'child', ref: 'parent', paint: {'line-width': 2}},
            {id: 'same_explicit', type: 'line', source: 's', 'source-layer': 'roads', minzoom: 5, maxzoom: 14, filter: ['==', 'class', 'primary'], layout: {'line-join': 'round'}, paint: {'line-width': 1}},
        ],
    },
    {
        name: 'different_minzoom_or_maxzoom_splits_groups',
        layers: [
            {id: 'z0', type: 'line', source: 's', 'source-layer': 'roads', layout: {'line-cap': 'butt'}},
            {id: 'z5', type: 'line', source: 's', 'source-layer': 'roads', minzoom: 5, layout: {'line-cap': 'butt'}},
            {id: 'z5_12', type: 'line', source: 's', 'source-layer': 'roads', minzoom: 5, maxzoom: 12, layout: {'line-cap': 'butt'}},
            {id: 'z5_dup', type: 'line', source: 's', 'source-layer': 'roads', minzoom: 5, layout: {'line-cap': 'butt'}},
        ],
    },
    {
        name: 'layout_key_order_is_normalized_and_visibility_is_ignored_or_grouped',
        layers: [
            {id: 'a', type: 'line', source: 's', 'source-layer': 'roads', layout: {'line-cap': 'round', 'line-join': 'bevel'}},
            {id: 'b', type: 'line', source: 's', 'source-layer': 'roads', layout: {'line-join': 'bevel', 'line-cap': 'round'}},
            {id: 'c', type: 'line', source: 's', 'source-layer': 'roads', layout: {'line-cap': 'round', 'line-join': 'miter'}},
        ],
    },
    {
        name: 'different_source_or_source_layer_or_filter_splits_groups',
        layers: [
            {id: 'a', type: 'fill', source: 's1', 'source-layer': 'land', filter: ['==', 'k', 1]},
            {id: 'b', type: 'fill', source: 's2', 'source-layer': 'land', filter: ['==', 'k', 1]},
            {id: 'c', type: 'fill', source: 's1', 'source-layer': 'water', filter: ['==', 'k', 1]},
            {id: 'd', type: 'fill', source: 's1', 'source-layer': 'land', filter: ['==', 'k', 2]},
            {id: 'e', type: 'fill', source: 's1', 'source-layer': 'land', filter: ['==', 'k', 1]},
        ],
    },
    {
        name: 'forward_ref_and_layout_expression_sharing',
        layers: [
            {id: 'child', ref: 'parent', paint: {'line-color': 'white'}},
            {id: 'parent', type: 'line', source: 's', 'source-layer': 'roads', layout: {'line-sort-key': ['get', 'rank']}, paint: {'line-color': 'black'}},
        ],
    },
];

const results = cases.map(({name, layers}) => {
    const groups = groupByLayout(derefLayers(layers)).map(g => g.map(l => l.id));
    return {name, layers, groups};
});

console.log(
    `{\n  "version": ${JSON.stringify(version)},\n  "cases": [\n    ${results.map(x => JSON.stringify(x)).join(',\n    ')}\n  ]\n}`,
);
