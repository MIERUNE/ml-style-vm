// Cross the original migration fixtures without reading any expected results.
import {readFileSync} from 'node:fs';
const fixture = JSON.parse(readFileSync(new URL('../../../tests/compatibility/migrate.json', import.meta.url), 'utf8'));
const cases = fixture.zooms.flatMap(zoom => fixture.prop_features.map((row, index) => {
    const feature = fixture.filter_features[index % fixture.filter_features.length];
    return {zoom, feature: {...feature, properties: {...feature.properties, ...row.properties}}};
}));
const sources = {roads: {type: 'geojson', data: {type: 'FeatureCollection', features: []}}};
for (const {filter} of fixture.filters) {
    for (const {layerType, section, property, value} of fixture.functions) {
        if (layerType !== 'line' || section !== 'paint') continue;
        const layer = {id: 'line', type: 'line', source: 'roads', filter, paint: {[property]: value}};
        const style = {version: 8, sources, layers: [layer]};
        console.log(JSON.stringify({style, layer: layer.id, paint: property, cases}));
    }
}
