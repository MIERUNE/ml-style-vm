import { readFileSync } from 'node:fs';
import { WASI } from 'node:wasi';

// Additional CPU-time check for probe.rs. Keep the regular WASI wall clock
// for every clock ID except CLOCK_MONOTONIC, which Rust Instant uses.
const wasi = new WASI({ version: 'preview1', args: ['label-probe', ...process.argv.slice(3)] });
const mod = new WebAssembly.Module(readFileSync(process.argv[2]));
const imports = wasi.getImportObject();
const clock = imports.wasi_snapshot_preview1.clock_time_get;
let calls = 0;
imports.wasi_snapshot_preview1.clock_time_get = (id, precision, out) => {
    if (id !== 1) return clock(id, precision, out);
    const { user, system } = process.threadCpuUsage();
    const view = new DataView(instance.exports.memory.buffer);
    view.setBigUint64(out, BigInt(user + system) * 1000n, true);
    calls++;
    return 0;
};
const instance = new WebAssembly.Instance(mod, imports);
process.exitCode = wasi.start(instance);
if (!calls) throw new Error('The probe did not use the thread clock');
