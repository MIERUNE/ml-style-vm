import { WASI } from 'node:wasi';
import { readFileSync } from 'node:fs';

const [file, dir, ...paths] = process.argv.slice(2);
const wasi = new WASI({
  version: 'preview1',
  args: ['probe', '/data/styles', ...paths.map(f => f.replace(dir, '/data'))],
  preopens: { '/data': dir },
});
const module = new WebAssembly.Module(readFileSync(file));
process.exitCode = wasi.start(new WebAssembly.Instance(module, wasi.getImportObject()));
