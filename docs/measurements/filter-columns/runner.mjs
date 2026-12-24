import { WASI } from 'node:wasi';
import { readFileSync } from 'node:fs';
import { basename } from 'node:path';

const [file, dir, ...tiles] = process.argv.slice(2);
const wasi = new WASI({
  version: 'preview1',
  args: ['probe', ...tiles.map(t => '/tiles/' + basename(t))],
  preopens: { '/tiles': dir },
});
const module = new WebAssembly.Module(readFileSync(file));
process.exitCode = wasi.start(new WebAssembly.Instance(module, wasi.getImportObject()));
