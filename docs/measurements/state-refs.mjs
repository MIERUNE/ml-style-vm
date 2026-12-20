// Same output from the Style Spec: findGlobalStateRefs via getGlobalStateRefs / globalStateRefs, and feature-state keys.
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
const [spec, ...files] = process.argv.slice(2);
const {featureFilter, normalizePropertyExpression, latest} = createRequire(import.meta.url)(spec);
function fsKeys(e, out) { if (e?.constructor?.name === 'CompoundExpression' && e.name === 'feature-state') { const a = e.args[0]; out.add(a?.constructor?.name === 'Literal' ? a.value : '*'); } e?.eachChild?.(c => fsKeys(c, out)); return out; }
for (const path of files) {
  let style; try { style = JSON.parse(readFileSync(path, 'utf8')); } catch { continue; }
  if (!Array.isArray(style?.layers)) continue;
  for (const layer of style.layers) {
    const out = (entry, keys) => console.log(JSON.stringify([path, layer.id, entry, keys]));
    try { if (layer.filter !== undefined) { const r = [...featureFilter(layer.filter, `layers.${layer.id}.filter`).getGlobalStateRefs()].sort(); if (r.length) out('filter', r); } } catch (e) { console.error(path, layer.id, e.message); }
    for (const section of ['layout', 'paint']) for (const [name, value] of Object.entries(layer[section] ?? {})) {
      const s = latest[`${section}_${layer.type}`]?.[name]; if (!s) continue;
      let e; try { e = normalizePropertyExpression(value, `layers.${layer.id}.${section}.${name}`, s); } catch { continue; }
      const r = [...(e.globalStateRefs ?? [])].sort(); if (r.length) out(`${section}.${name}`, r);
      const f = e._styleExpression ? fsKeys(e._styleExpression.expression, new Set()) : new Set();
      if (f.size) out(`fs.${section}.${name}`, f.has('*') ? '*' : [...f].sort());
    }
  }
}
