// One v8 document, one named layer, one paint property and the shared expression contexts.
import {isDeepStrictEqual} from 'node:util';

function snapshot(doc, req, spec, contexts, encode) {
    const errors = spec.validateStyleMin(doc, spec.latest).map(e => e.message);
    if (errors.length) return {valid: false, errors};
    const layer = spec.derefLayers(doc.layers).find(l => l.id === req.layer);
    const property = spec.latest['paint_' + layer?.type]?.[req.paint];
    if (!layer || !property) throw Error('Unknown target layer or paint property');
    const state = Object.fromEntries(Object.entries(doc.state ?? {})
        .filter(([, def]) => def && Object.hasOwn(def, 'default'))
        .map(([k, def]) => [k, def.default]));
    let filter, paint;
    try {
        if (layer.filter !== undefined) filter = spec.featureFilter(layer.filter, layer.id + '.filter', state);
        const raw = layer.paint?.[req.paint] ?? property.default;
        paint = spec.normalizePropertyExpression(raw, req.paint, property, state);
    } catch (e) {
        return {valid: true, compiled: false, error: String(e.message ?? e)};
    }
    const results = contexts.map(({globals, feature, featureState, availableImages}) => {
        let matches, value;
        try {
            matches = filter ? Boolean(filter.filter(globals, feature)) : true;
            value = paint.evaluate(globals, feature, featureState, undefined, availableImages);
        } catch (e) {
            return {exception: {name: e.name, message: e.message}};
        }
        return {filter: matches, paint: encode(value)};
    });
    return {valid: true, compiled: true, results};
}

function inspect(req, spec, context, encode) {
    if (req.style?.version !== 8 || typeof req.layer !== 'string' || typeof req.paint !== 'string' ||
        !Array.isArray(req.cases) || !req.cases.length ||
        ['expression', 'assertTrue', 'globalState'].some(k => Object.hasOwn(req, k)) ||
        (Object.hasOwn(req, 'expectValid') && typeof req.expectValid !== 'boolean')) {
        throw Error('Expected a v8 style, layer, paint and non-empty cases');
    }
    const contexts = req.cases.map(context);
    const before = snapshot(req.style, req, spec, contexts, encode);
    const report = {status: 'style', before};
    if (!before.valid || !before.compiled) return report;
    let migrated;
    try {
        migrated = spec.migrate(structuredClone(req.style));
        report.idempotent = isDeepStrictEqual(migrated, spec.migrate(structuredClone(migrated)));
    } catch (e) {
        report.migrationError = {name: e.name, message: e.message};
        return report;
    }
    report.after = snapshot(migrated, req, spec, contexts, encode);
    report.migrated = migrated;
    return report;
}

// The evaluator warns when a property falls back to its default. Capture those
// messages per synchronous request so that batch stderr stays readable.
export function evaluateStyle(req, spec, context, encode) {
    const warn = console.warn;
    const warnings = new Set();
    try {
        console.warn = (...args) => warnings.add(args.join(' '));
        const result = inspect(req, spec, context, encode);
        if (warnings.size) result.warnings = [...warnings];
        return result;
    } finally {
        console.warn = warn;
    }
}
