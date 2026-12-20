// Run a Rust benchmark in Node. Cargo supplies the exact artifact path.
import {execFileSync} from 'node:child_process';
import {readFileSync} from 'node:fs';
import {wasmEnv, type WasmMode} from '../../scripts/wasm-build.ts';

export function buildBenchmark(bench: string, mode: WasmMode, compare = false) {
    const args = ['build', '--locked', '--release', '--target', 'wasm32-unknown-unknown', '--bench', bench, '--message-format=json'];
    if (compare) args.push('--features', 'internal-testing');
    const output = execFileSync('cargo', args, {
        cwd: new URL('../../', import.meta.url),
        env: wasmEnv(mode),
        encoding: 'utf8',
        stdio: ['ignore', 'pipe', 'inherit'],
    });
    let path: string | undefined;
    for (const line of output.trim().split('\n')) {
        const event = JSON.parse(line);
        if (event.reason === 'compiler-message') process.stderr.write(event.message.rendered);
        if (event.reason === 'compiler-artifact' && event.target.name === bench && event.target.kind.includes('bench')) {
            path = event.executable;
        }
    }
    if (!path) throw new Error('Cargo did not report the benchmark');
    return readFileSync(path);
}
