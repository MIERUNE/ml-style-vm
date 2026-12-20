// Count feature-state / global-state references per section and property in style JSON files.
import {readFileSync} from 'node:fs';
import {createHash} from 'node:crypto';
const seen = new Set(), out = {files: 0, fsProps: {}, gsProps: {}, fsComputed: 0, fsKeys: {}, gsKeys: {}, fsZoom: 0, fsTotal: 0, withState: []};
function walk(v, f) { if (Array.isArray(v)) { f(v); v.forEach(x => walk(x, f)); } else if (v && typeof v === 'object') Object.values(v).forEach(x => walk(x, f)); }
function refs(v) { const r = {fs: [], gs: [], zoom: false}; walk(v, a => {
  if (a[0] === 'feature-state') r.fs.push(typeof a[1] === 'string' ? a[1] : null);
  if (a[0] === 'global-state') r.gs.push(a[1]);
  if (a[0] === 'zoom' && a.length === 1) r.zoom = true; }); return r; }
for (const path of process.argv.slice(2)) {
  let s; try { s = readFileSync(path); } catch { continue; }
  const h = createHash('sha256').update(s).digest('hex'); if (seen.has(h)) continue; seen.add(h);
  let style; try { style = JSON.parse(s); } catch { continue; }
  if (!Array.isArray(style?.layers)) continue;
  out.files++; let any = false;
  for (const layer of style.layers) for (const section of ['filter', 'layout', 'paint']) {
    const entries = section === 'filter' ? (layer.filter ? [['filter', layer.filter]] : []) : Object.entries(layer[section] ?? {});
    for (const [name, value] of entries) {
      const r = refs(value);
      for (const k of r.fs) { out.fsTotal++; any = true; if (k === null) out.fsComputed++; else out.fsKeys[k] = (out.fsKeys[k] ?? 0) + 1; }
      if (r.fs.length) { const key = `${section}.${layer.type}.${name}`; out.fsProps[key] = (out.fsProps[key] ?? 0) + 1; if (r.zoom) out.fsZoom++; }
      for (const k of r.gs) { any = true; out.gsKeys[k] = (out.gsKeys[k] ?? 0) + 1; }
      if (r.gs.length) { const key = `${section}.${name}`; out.gsProps[key] = (out.gsProps[key] ?? 0) + 1; }
    }
  }
  if (any) out.withState.push(path.replace(/.*\/tests\//, ''));
}
const top = o => Object.entries(o).sort((a, b) => b[1] - a[1]).slice(0, 15);
console.log(JSON.stringify({files: out.files, filesWithState: out.withState.length, fsTotal: out.fsTotal, fsComputed: out.fsComputed, fsWithZoom: out.fsZoom, fsProps: top(out.fsProps), fsKeys: top(out.fsKeys), gsProps: top(out.gsProps), gsKeys: top(out.gsKeys).length}, null, 1));
