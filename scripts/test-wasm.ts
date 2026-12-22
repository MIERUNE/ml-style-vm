// Execute the native conformance suite's fixture loop on wasm32-unknown-unknown.
import {execFileSync} from 'node:child_process';
import {readFileSync} from 'node:fs';
import {wasmEnv, wasmModes, type WasmMode} from './wasm-build.ts';

function run(mode: WasmMode) {
    const samples: number[] = [];
    const output = execFileSync('cargo', [
        'test', '--locked', '--release', '--no-run', '--target', 'wasm32-unknown-unknown',
        '--test', 'expression', '--message-format=json-render-diagnostics',
    ], {env: wasmEnv(mode), cwd: new URL('../', import.meta.url), encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit']});
    const artifact = output.trim().split('\n').map(line => JSON.parse(line)).find(
        e => e.reason === 'compiler-artifact' && e.target.name === 'expression' && e.target.kind.includes('test')
    );
    if (!artifact?.executable) throw new Error('No expression test artifact from Cargo');

    const module = new WebAssembly.Module(readFileSync(artifact.executable));
    const instance = new WebAssembly.Instance(module, {
        env: {
            color_sample(r: number, g: number, b: number, a: number) {
                samples.push(r, g, b, a);
            },
            mismatch(ptr: number, len: number) {
                const memory = instance.exports.memory as WebAssembly.Memory;
                console.error('Fixture mismatch:', new TextDecoder().decode(new Uint8Array(memory.buffer, ptr, len)));
            },
        },
    });
    const count = (instance.exports.run_expressions as () => number)();
    if (!count) throw new Error('No expression fixtures executed');
    console.log(mode, 'WASM expression fixtures checked:', count);

    const stackCases = (instance.exports.run_stack_headroom as () => number)();
    if (stackCases < 5) throw new Error(`Expected >=5 WASM stack headroom cases, got ${stackCases}`);
    console.log(mode, 'WASM low-stack headroom cases checked:', stackCases);
    (instance.exports.run_color_samples as () => void)();
    return samples;
}

const [scalar, simd] = wasmModes.map(run);
if (!scalar.length || scalar.length !== simd.length) throw new Error('Missing Wasm color samples');
const mismatch = scalar.findIndex((v, i) => !Object.is(v, simd[i]));
if (mismatch !== -1) {
    throw new Error(`Wasm color channel ${mismatch} differs: ${scalar[mismatch]} vs ${simd[mismatch]}`);
}
console.log('Identical scalar and SIMD colors (sRGB and Display P3):', scalar.length / 8);
