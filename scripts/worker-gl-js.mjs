// Shared local GL JS checkout and pinned Style Spec for worker tests and benchmarks.
import {ok, strictEqual} from 'node:assert';
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

const {ML_GL_JS_ROOT: root, ML_STYLE_SPEC: spec} = process.env;
ok(root && spec, 'Set ML_GL_JS_ROOT and ML_STYLE_SPEC');
export const load = path => JSON.parse(readFileSync(path, 'utf8'));
strictEqual(load(resolve(spec, 'package.json')).version, load('reference/style-spec.json').version);
export const requireGL = createRequire(resolve(root, 'package.json'));
const {VectorTile} = requireGL('@mapbox/vector-tile');
const {PbfReader} = requireGL('pbf');
const {rolldown} = await import(pathToFileURL(requireGL.resolve('rolldown')));
const specModule = resolve(spec, 'dist/index.mjs');
export const {derefLayers} = await import(pathToFileURL(specModule));
export function decodeTile(bytes) {
    return new VectorTile(new PbfReader(bytes));
}

export async function workerModule({paint = false, buckets = false}) {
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
    return import('data:text/javascript;base64,' + Buffer.from(code).toString('base64'));
}
