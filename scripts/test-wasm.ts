// Execute the native conformance suite's fixture loop on wasm32-unknown-unknown.
import {execFileSync} from 'node:child_process';
import {readFileSync} from 'node:fs';

const output = execFileSync('cargo', [
    'test', '--locked', '--release', '--no-run', '--target', 'wasm32-unknown-unknown',
    '--test', 'expression', '--message-format=json-render-diagnostics',
], {cwd: new URL('../', import.meta.url), encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit']});
const artifact = output.trim().split('\n').map(line => JSON.parse(line)).find(
    e => e.reason === 'compiler-artifact' && e.target.name === 'expression' && e.target.kind.includes('test')
);
if (!artifact?.executable) throw new Error('No expression test artifact from Cargo');

const module = new WebAssembly.Module(readFileSync(artifact.executable));
const instance = new WebAssembly.Instance(module, {
    env: {
        mismatch(ptr: number, len: number) {
            const memory = instance.exports.memory as WebAssembly.Memory;
            console.error('Fixture mismatch:', new TextDecoder().decode(new Uint8Array(memory.buffer, ptr, len)));
        },
    },
});
const count = (instance.exports.run_expressions as () => number)();
if (!count) throw new Error('No expression fixtures executed');
console.log('WASM expression fixtures checked:', count);

const stackCases = (instance.exports.run_stack_headroom as () => number)();
if (stackCases < 5) throw new Error(`Expected >=5 WASM stack headroom cases, got ${stackCases}`);
console.log('WASM low-stack headroom cases checked:', stackCases);
