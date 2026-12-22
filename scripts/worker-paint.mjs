// Loaded by worker-tiles.mjs through Rolldown. Keep the worker and its binders
// in one module graph so GL JS's property class identity checks still apply.
import {ok, strictEqual} from 'node:assert';
import {ProgramConfiguration} from 'gl-js/data/program_configuration.ts';
import {EvaluationParameters} from 'gl-js/style/evaluation_parameters.ts';
export {StyleLayerIndex} from 'gl-js/style/style_layer_index.ts';

export const properties = new Set([
    'line-width', 'line-opacity', 'line-gap-width', 'line-offset', 'line-blur', 'line-color',
    'fill-color', 'fill-outline-color', 'fill-opacity',
]);

export function paintSamples(layer, zoom, rows, hits) {
    layer.recalculate(new EvaluationParameters(zoom), []);
    const config = new ProgramConfiguration(layer, zoom, key => properties.has(key));
    // Give each filter hit one vertex. This checks the actual attribute writer
    // independently of how many vertices GL JS tessellates for a feature.
    for (const [i, hit] of hits.entries()) {
        config.populatePaintArrays(i + 1, rows[hit], {imagePositions: {}});
    }
    const columns = {};
    for (const [key, binder] of Object.entries(config.binders)) {
        const array = binder.paintVertexArray;
        if (!array) continue; // Uniform, including camera-only expressions.
        const kind = binder.expression.kind;
        ok(kind === 'source' || kind === 'composite');
        const width = (kind === 'source' ? 1 : 2) * (key.endsWith('-color') ? 2 : 1);
        strictEqual(array.length, hits.length);
        strictEqual(array.bytesPerElement, width * 4);
        columns[key] = {kind, bits: Array.from(new Uint32Array(array.arrayBuffer, 0, hits.length * width))};
    }
    return columns;
}
