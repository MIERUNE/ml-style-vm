// Run from the repository root with a built GL JS checkout and its dev dependencies.
// --line-paint also checks line attributes before sorting or geometry work.
// --buckets checks line and fill ranges. Select a single bucket type for a state fixture.
import {ok, strictEqual} from 'node:assert';
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

const {ML_GL_JS_ROOT: root, ML_STYLE_SPEC: spec} = process.env;
ok(root && spec, 'Set ML_GL_JS_ROOT and ML_STYLE_SPEC');
const load = path => JSON.parse(readFileSync(path, 'utf8'));
strictEqual(load(resolve(spec, 'package.json')).version, load('reference/style-spec.json').version);
const requireGL = createRequire(resolve(root, 'package.json'));
const {VectorTile} = requireGL('@mapbox/vector-tile');
const {PbfReader} = requireGL('pbf');
const {rolldown} = await import(pathToFileURL(requireGL.resolve('rolldown')));
const specModule = resolve(spec, 'dist/index.mjs');
const {derefLayers} = await import(pathToFileURL(specModule));
const mode = process.argv[2];
const buckets = ['--buckets', '--line-buckets', '--fill-buckets'].includes(mode);
const paint = buckets || mode === '--line-paint';
const types = mode === '--buckets' ? ['line', 'fill'] : [mode === '--fill-buckets' ? 'fill' : 'line'];

// Bundle the worker's real TypeScript implementation, including generated
// property tables. Resolve its Style Spec imports to the same pinned package.
const bundle = await rolldown({
    input: buckets ? 'scripts/worker-buckets.mjs' :
        paint ? 'scripts/worker-paint.mjs' : resolve(root, 'src/style/style_layer_index.ts'),
    platform: 'node',
    resolve: {alias: {'@maplibre/maplibre-gl-style-spec': specModule, 'gl-js': resolve(root, 'src')}},
    onLog(level, log, forward) {
        if (log.code !== 'CIRCULAR_DEPENDENCY') forward(level, log);
    },
});
const {output} = await bundle.generate({format: 'es'});
await bundle.close();
strictEqual(output.length, 1);
// Keep assertion messages visible when Node prints a stack from the bundle.
const code = output[0].code + '\n//# sourceURL=gl-js-worker-bundle.mjs\n';
const {StyleLayerIndex, paintSamples, bucketRanges, stateFrames} = await import(
    'data:text/javascript;base64,' + Buffer.from(code).toString('base64'));

function worker(style, source, zoom) {
    ok(Number.isInteger(zoom) && zoom >= 0);
    ok(style.sources[source]?.type === 'vector', 'Expected a vector source');
    ok(!style.state && !style.sources[source].promoteId, 'State and promoted IDs are outside this comparison');
    const layers = derefLayers(style.layers).filter(l => l.source === source);
    // WorkerTile floors minzoom for bucket construction. The VM checks display zoom.
    ok(layers.every(l => Number.isInteger(l.minzoom ?? 0)), 'Fractional minzoom needs host rounding');
    const index = new StyleLayerIndex(layers);
    const families = index.familiesBySource[source];
    ok(families, 'No worker layers for ' + source);
    return features => {
        const results = Object.create(null);
        const columns = Object.create(null);
        const ranges = Object.create(null);
        for (const [name, groups] of Object.entries(families)) {
            const rows = features(name);
            if (!rows?.length) continue;
            for (const family of groups) {
                const head = family[0];
                if (head.isHidden(zoom, true)) continue;
                const filter = head.getTileFilter();
                ok(!filter.needGeometry && !head._featureFilter.needCamera, 'Unsupported filter in ' + head.id);
                const hits = [];
                for (const [i, feature] of rows.entries()) {
                    if (filter.filter({zoom}, feature)) hits.push(i);
                }
                (results[name] ??= []).push({ids: family.map(l => l.id), hits});
                if (paint && types.includes(head.type) && hits.length) {
                    for (const layer of family) {
                        const values = paintSamples(layer, zoom, rows, hits);
                        if (Object.keys(values).length) columns[layer.id] = values;
                    }
                    if (buckets && family.some(l => columns[l.id])) {
                        const spans = bucketRanges(family, zoom, rows, hits, columns);
                        for (const layer of family) if (columns[layer.id]) ranges[layer.id] = spans;
                    }
                }
            }
        }
        if (buckets) return {families: results, paint: columns, ranges};
        return paint ? {families: results, paint: columns} : results;
    };
}

const [stylePath, source, z, ...files] = process.argv.slice(paint ? 3 : 2);
if (buckets && stylePath === '--fixture') {
    strictEqual(types.length, 1, 'Choose --line-buckets or --fill-buckets with --fixture');
    const {style, zoom, features, updates} = load(`tests/compatibility/${types[0]}-bucket.json`);
    const {default: Point} = requireGL('@mapbox/point-geometry');
    const rows = features.map(({id, properties, lines, rings}) => ({
        id, properties, type: rings ? 3 : 2, extent: 8192,
        loadGeometry: () => (rings ?? lines).map(path => path.map(([x, y]) => new Point(x, y))),
    }));
    console.log(JSON.stringify(stateFrames(derefLayers(style.layers), zoom, rows, updates)));
} else if (stylePath === '--fixture') {
    const {style, source, zoom, features} = load('tests/compatibility/worker-tiles.json');
    console.log(JSON.stringify(worker(style, source, zoom)(name => features[name])));
} else {
    ok(files.length, 'Expected STYLE SOURCE ZOOM TILE.mvt ...');
    const evaluate = worker(load(stylePath), source, Number(z));
    for (const path of files) {
        const tile = new VectorTile(new PbfReader(readFileSync(path)));
        console.log(JSON.stringify(evaluate(name => {
            const layer = tile.layers[name];
            return layer && Array.from({length: layer.length}, (_, i) => layer.feature(i));
        })));
    }
}
