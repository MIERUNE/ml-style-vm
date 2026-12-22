// Rolldown loads this adapter and the generated GL JS layer classes together.
import {deepStrictEqual, ok, strictEqual} from 'node:assert';
import {FillBucket} from 'gl-js/data/bucket/fill_bucket.ts';
import {FillBucketBuilder} from 'gl-js/data/bucket/fill_bucket_builder.ts';
import {LineBucket} from 'gl-js/data/bucket/line_bucket.ts';
import {LineBucketBuilder} from 'gl-js/data/bucket/line_bucket_builder.ts';
import {FeaturePositionMap} from 'gl-js/data/feature_position_map.ts';
import {loadGeometry} from 'gl-js/data/load_geometry.ts';
import {LineAtlas} from 'gl-js/render/line_atlas.ts';
import {SubdivisionGranularitySetting} from 'gl-js/render/subdivision_granularity_settings.ts';
import {EvaluationParameters} from 'gl-js/style/evaluation_parameters.ts';
import {properties, StyleLayerIndex} from './worker-paint.mjs';
export {EvaluationParameters, StyleLayerIndex, properties};
export {paintSamples} from './worker-paint.mjs';

function create(layers, zoom) {
    const fill = layers[0].type === 'fill';
    if (fill) strictEqual(layers[0].paint.get('fill-rounded-corner-distance'), 0, 'Rounded fills need tile coordinates');
    const params = {layers, zoom, index: 0, overscaling: 1, pixelRatio: 1};
    const bucket = fill ? new FillBucket(params) : new LineBucket(params);
    const builder = fill ? new FillBucketBuilder(bucket) : new LineBucketBuilder(bucket);
    return {bucket, builder, fill};
}

// Keep GL JS responsible for the two atlas-dependent dash buffers even
// when the guest writes the numeric and color paint columns.
function dashBinders(bucket, layers) {
    const result = [];
    for (const layer of layers) {
        if (layer.type === 'line' && !layer.paint.get('line-dasharray').isConstant()) {
            const binder = bucket.programConfigurations.get(layer.id).binders['line-dasharray'];
            ok(binder?.zoomInPaintVertexArray && binder.zoomOutPaintVertexArray);
            result.push(binder);
        }
    }
    return result;
}

// Match the style's shared atlas in the pinned GL JS checkout.
export const createSharedAtlas = () => new LineAtlas(256, 512);

export function atlasPositions(dependencies, atlas) {
    const positions = {};
    for (const [key, dash] of Object.entries(dependencies)) {
        positions[key] = atlas.getDash(dash.dasharray, dash.round);
        ok(positions[key], 'Dash atlas capacity exceeded');
    }
    return positions;
}

// A bucket-local LineAtlas appends new rows without moving earlier ones.
// Resolve keys in the builder's layer and zoom order, including keys of
// features that will emit no vertices.
function resolveDashes(atlas, dependencies, positions, binders, feature) {
    function resolve(key) {
        if (positions[key]) return;
        const dash = dependencies[key];
        positions[key] = atlas.getDash(dash.dasharray, dash.round);
        ok(positions[key], 'Dash atlas capacity exceeded');
    }
    for (const binder of binders) {
        const {min, mid, max} = feature.dashes[binder.layerId];
        resolve(min);
        resolve(mid);
        resolve(max);
    }
}

function captureEnds(bucket, ends, binders, runs) {
    let count = 0;
    const populate = bucket.programConfigurations.populatePaintArrays;
    bucket.programConfigurations.populatePaintArrays = (end, feature, index, options) => {
        strictEqual(index, count++);
        ends[index] = end;
        if (runs) runs.append(end, feature.dashes);
        else for (const binder of binders) binder.populatePaintArray(end, feature, options);
    };
    return () => {
        strictEqual(count, ends.length);
        strictEqual(ends.at(-1) ?? 0, bucket.layoutVertexArray.length);
        // Do not retain a view into Wasm across an asynchronous reply.
        if (runs) {
            bucket.programConfigurations.populatePaintArrays = populate;
            runs.seal();
        }
    };
}

// Only for preselected and sorted rows.
// Keep the scaled coordinates on the tile-local feature. GL JS loadGeometry
// modifies points in place, so applying it twice would scale them twice.
export function buildDirect(layers, zoom, featureAt, ids, ends, peak, mode, defer) {
    const {bucket, builder, fill} = create(layers, zoom);
    const canonical = fill ? {z: zoom} : undefined;
    const subdivision = SubdivisionGranularitySetting.noSubdivision;
    const images = {}, dashDependencies = {};
    const binders = dashBinders(bucket, layers);
    const runs = binders.length ? defer?.(binders) : undefined;
    const check = captureEnds(bucket, ends, binders, runs);
    const atlas = binders.length && !runs ? new LineAtlas(1024, 1024) : null;
    const stream = binders.length && (mode === 'stream' || mode === 'reread' || mode === 'firstFit' || mode === 'longest');
    const discard = stream && mode === 'reread';
    let loads = 0;
    function load(id, i) {
        // The guest marks final uses before the builder overwrites each end.
        const final = discard || ends[i] !== 0;
        const feature = featureAt(id, final);
        const fresh = !feature.geometry;
        if (fresh) {
            feature.geometry = loadGeometry(feature);
            loads++;
        }
        peak?.load(feature.geometry, fresh, final, !!atlas && !stream);
        if (fresh && !final) featureAt.retain?.(id, feature);
        return feature;
    }
    // The pinned GL JS builder gathers dependencies in draw order before
    // tessellation. Dash keys belong to the family, not the cached source row.
    function dashed(id, i) {
        const {type, id: featureId, properties, geometry} = load(id, i);
        const feature = {type, id: featureId, properties, geometry, dashes: {}};
        builder.addLineDashDependencies(layers, feature, zoom, {dashDependencies});
        return feature;
    }
    const pending = atlas && !stream ? Array.from(ids, dashed) : null;
    const dashes = pending ? atlasPositions(dashDependencies, atlas) : {};
    if (pending) peak?.sample();
    for (let i = 0; i < ids.length; i++) {
        const feature = pending ? pending[i] : stream ? dashed(ids[i], i) : load(ids[i], i);
        if (stream && !runs) resolveDashes(atlas, dashDependencies, dashes, binders, feature);
        if (fill) builder.addFeature(feature, feature.geometry, i, canonical, images, subdivision);
        else builder.addFeature(feature, feature.geometry, i, canonical, images, dashes, subdivision);
    }
    check();
    peak?.endBucket();
    return {bucket, loads, dashDependencies, atlas, runs};
}

export function build(layers, zoom, rows, ends, shared) {
    const {bucket, builder, fill} = create(layers, zoom);
    const options = {
        featureIndex: {insert() {}}, // Query indexing is independent of the paint arrays.
        iconDependencies: {}, patternDependencies: {}, glyphDependencies: {}, dashDependencies: {},
        availableImages: [], subdivisionGranularity: SubdivisionGranularitySetting.noSubdivision,
    };
    const configs = bucket.programConfigurations;
    const populate = configs.populatePaintArrays.bind(configs);
    const ranges = [];
    // A missing ID leaves no entry in the transferable feature map. Observe
    // every emitted range, including empty ones, at the actual writer instead.
    // During the benchmark the guest supplies sorted rows and writes paint.
    // Give it one end per row without running the GL JS paint binders too.
    const check = ends && captureEnds(bucket, ends, dashBinders(bucket, layers));
    if (!ends) configs.populatePaintArrays = (end, feature, index, opts) => {
        strictEqual(feature.index, index);
        ok(end >= (ranges.at(-1)?.[1] ?? 0));
        ranges.push([index, end]);
        populate(end, feature, index, opts);
    };
    const features = rows.map((feature, index) => ({feature, id: feature.id, index, sourceLayerIndex: 0}));
    // Replay non-polar tiles without subdivision or geographic inputs.
    builder.populate(features, options, fill ? {z: zoom} : undefined);
    strictEqual(Object.keys(options.patternDependencies).length, 0, 'Patterns need a sprite atlas');
    const atlas = Object.keys(options.dashDependencies).length ? shared?.atlas ?? new LineAtlas(1024, 1024) : null;
    const dashPositions = atlasPositions(options.dashDependencies, atlas);
    if (shared && atlas) {
        // WorkerTile populates all families before asking for positions.
        // Repeated keys keep their first slot in the tile's request.
        Object.assign(shared.positions, dashPositions);
        for (const feature of builder.patternFeatures) {
            shared.pendingRows++;
            for (const part of feature.geometry) shared.pendingPoints += part.length;
        }
    }
    builder.build({options, patternPositions: {}, dashPositions});
    if (ends) check();
    else strictEqual(ranges.at(-1)?.[1] ?? 0, bucket.layoutVertexArray.length);
    return {bucket, ranges, dashDependencies: options.dashDependencies, atlas};
}

// A feature writes the same paint to all its vertices. Check the entire
// range before serializing just one row per nonempty range.
function samples({bucket, ranges}, layer) {
    const {binders} = bucket.programConfigurations.get(layer.id);
    const columns = {};
    for (const [key, binder] of Object.entries(binders)) {
        const array = binder.paintVertexArray;
        if (!properties.has(key) || !array) continue;
        strictEqual(array.length, bucket.layoutVertexArray.length);
        const stride = array.bytesPerElement / 4;
        const words = new Uint32Array(array.arrayBuffer, 0, array.length * stride);
        const bits = [];
        let start = 0;
        for (const [index, end] of ranges) {
            if (start === end) continue;
            for (let p = (start + 1) * stride; p < end * stride; p++) {
                if (words[p] !== words[p - stride]) {
                    throw Error(`${layer.id} ${key} feature ${index} changed inside [${start}, ${end}) at word ${p}`);
                }
            }
            bits.push(...words.subarray(start * stride, (start + 1) * stride));
            start = end;
        }
        columns[key] = bits;
    }
    return columns;
}

export function bucketRanges(layers, zoom, rows, hits, paint) {
    const result = build(layers, zoom, rows);
    const positions = new Map(hits.map((index, i) => [index, i]));
    deepStrictEqual(result.ranges.map(([i]) => i).sort((a, b) => a - b), hits);
    for (const layer of layers) {
        const actual = samples(result, layer);
        const expected = paint[layer.id] ?? {};
        deepStrictEqual(Object.keys(actual).sort(), Object.keys(expected).sort());
        for (const [key, values] of Object.entries(actual)) {
            const bits = expected[key].bits;
            const stride = bits.length / hits.length;
            let cursor = 0, start = 0;
            for (const [index, end] of result.ranges) {
                if (start === end) continue;
                const offset = positions.get(index) * stride;
                for (let j = 0; j < stride; j++) {
                    strictEqual(values[cursor++], bits[offset + j], `${layer.id} ${key} feature ${index} word ${j}`);
                }
                start = end;
            }
            strictEqual(cursor, values.length);
        }
    }
    return result.ranges;
}

// Simulate the worker transfer that indexes all the ranges for each ID,
// including repeated IDs. Each event supplies the new state of the listed IDs.
export function stateFrames(layers, zoom, rows, updates) {
    const index = new StyleLayerIndex(layers);
    const families = index.familiesBySource.map[layers[0]['source-layer']];
    strictEqual(families.length, 1);
    const family = families[0];
    for (const layer of family) layer.recalculate(new EvaluationParameters(zoom), []);
    const result = build(family, zoom, rows);
    const {bucket, ranges} = result;
    const configs = bucket.programConfigurations;
    configs._featureMap = FeaturePositionMap.deserialize(FeaturePositionMap.serialize(configs._featureMap, []));
    bucket.stateDependentLayers = family.filter(l => bucket.stateDependentLayerIds.includes(l.id));
    const snapshot = () => Object.fromEntries(family.map(l => [l.id, samples(result, l)]));
    const frames = [snapshot()];
    for (const changes of updates) {
        bucket.update(changes, {feature: i => rows[i]}, {}, {});
        frames.push(snapshot());
    }
    // A hole and a second exterior ring can have identical vertex counts.
    // Record triangle count too so an incorrect winding cannot pass silently.
    if (family[0].type === 'fill') return {ranges, triangles: bucket.indexArray.length, frames};
    return {ranges, frames};
}
