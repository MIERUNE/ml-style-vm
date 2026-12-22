// Instrument the evaluator alone. Cargo supplies the exact artifacts for this build.
import {execFileSync, spawnSync} from 'node:child_process';
import {mkdirSync, readFileSync, writeFileSync} from 'node:fs';
import {dirname, join} from 'node:path';

const target = process.env.FUZZ_TARGET ?? 'expression';
if (target !== 'expression' && target !== 'style' && target !== 'archive' && target !== 'document') {
    throw new Error('FUZZ_TARGET must be expression, style, document or archive.');
}
const binaryInput = target === 'archive' || target === 'document';
const mutator = binaryInput ? 'raw' : (process.env.FUZZ_MUTATOR ?? 'typed');
if (!['typed', 'mixed', 'raw'].includes(mutator)) throw new Error('FUZZ_MUTATOR must be typed, mixed or raw.');
const root = join(process.env.CARGO_TARGET_DIR ?? 'target', 'fuzz');
const out = target === 'expression' ? root : join(root, target);
const corpus = join(out, 'corpus');
const binary = join(out, target);
const args = process.argv.slice(2);
const testMutator = args.length === 1 && args[0] === '--test-mutator';
const archive = binaryInput && !testMutator;
const features = archive ? 'archive' : 'internal-verify-vm,internal-testing';
const runtime = process.env.LIBFUZZER;
if (!runtime && !testMutator) throw new Error('Set LIBFUZZER to the LLVM libclang_rt.fuzzer archive (see docs/development.md).');

const messages = execFileSync('cargo', [
    // Share one instrumented build per feature set. Keep each input corpus separate.
    'rustc', '--locked', '--release', '--target-dir', archive ? join(root, 'archive') : root, '--lib', '--features', features,
    '--message-format=json-render-diagnostics', '--', '-Cpasses=sancov-module',
    '-Cllvm-args=-sanitizer-coverage-level=3', '-Cllvm-args=-sanitizer-coverage-inline-8bit-counters',
    '-Cllvm-args=-sanitizer-coverage-pc-table', '-Cllvm-args=-sanitizer-coverage-trace-compares',
], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'inherit'],
    // The separate rustc link below needs native objects in the rlibs, even with release LTO enabled.
    env: {...process.env, CARGO_PROFILE_RELEASE_LTO: 'false'},
});
const deps = new Set<string>();
const externs: string[] = [];
for (const line of messages.trim().split('\n')) {
    const msg = JSON.parse(line);
    if (msg.reason !== 'compiler-artifact') continue;
    const lib = msg.filenames.find((path: string) => path.endsWith('.rlib'));
    if (!lib) continue;
    deps.add('-Ldependency=' + dirname(lib));
    if (['ml_style_vm', 'serde_json'].includes(msg.target.name)) {
        externs.push('--extern', msg.target.name + '=' + lib);
    }
}
mkdirSync(out, {recursive: true});
// Keep the C++ runtime after the static fuzzer archive for linkers using --as-needed.
const link = runtime ? ['-Clink-arg=' + runtime, process.platform === 'darwin' ? '-Clink-arg=-lc++' : '-Clink-arg=-lstdc++'] : [];
if (testMutator) {
    const tests = join(root, 'mutator-tests');
    // Compiler-backed tests need the coverage callbacks from libFuzzer.
    if (!runtime) console.warn('Set LIBFUZZER to include the compiler checks.');
    execFileSync('rustc', [
        '--edition=2024', '--test', '--cfg', 'fuzz_typed', ...(runtime ? ['--cfg', 'verify_types', ...link] : []),
        ...deps, ...externs, 'fuzz/mutator.rs', '-o', tests,
    ], {stdio: 'inherit'});
    execFileSync(tests, [], {stdio: 'inherit'});
    process.exit(0);
}
// On macOS libFuzzer looks up the callback by name, so the linker would otherwise strip it.
const symbol = process.platform === 'darwin' ? '_LLVMFuzzerCustomMutator' : 'LLVMFuzzerCustomMutator';
execFileSync('rustc', [
    '--edition=2024', '-O', '-Cpanic=abort', ...link,
    ...(archive ? ['--cfg', 'feature="archive"'] : []),
    ...(mutator === 'raw' ? ['--cfg', 'fuzz_raw'] : ['-Clink-arg=-Wl,-u,' + symbol]),
    ...(mutator === 'typed' ? ['--cfg', 'fuzz_typed'] : []), ...deps, ...externs,
    `fuzz/${target}.rs`, '-o', binary,
], {stdio: 'inherit'});

const env: NodeJS.ProcessEnv = {...process.env};
if (args.every(arg => arg.startsWith('-'))) {
    mkdirSync(corpus, {recursive: true});
    if (target === 'archive') {
        const seeds = join(out, 'seeds');
        mkdirSync(seeds, {recursive: true});
        env.ARCHIVE_SEED_DIR = seeds;
        args.push(corpus, seeds);
    } else if (target === 'document') {
        const seeds = join(out, 'seeds');
        mkdirSync(seeds, {recursive: true});
        writeFileSync(join(seeds, 'minimal'), Buffer.from([0]));
        writeFileSync(join(seeds, 'forward-refs'), Buffer.from([2, 2, 0, 1, 0, 4, 3, 8, 24, 40, 7, 3]));
        args.push(corpus, seeds);
    } else {
        const fixtures = JSON.parse(readFileSync('tests/expressions.json', 'utf8'));
        const cases = Object.values<{expression: unknown}>(fixtures);
        const inputs = cases.map(f => f.expression);
        inputs.push(...JSON.parse(readFileSync('fuzz/style-seeds.json', 'utf8')));
        const expressions = [...new Set(inputs.map(input => JSON.stringify(input)))];
        // Keep leftover numbered files out of the input when the fixture set shrinks.
        const seeds = join(out, 'seeds', `unique-${expressions.length}`);
        mkdirSync(seeds, {recursive: true});
        for (const [i, expression] of expressions.entries()) {
            writeFileSync(join(seeds, String(i)), expression);
        }
        writeFileSync(join(seeds, 'precision'), '["number-format",1,{"max-fraction-digits":1e30}]');
        args.push(corpus, seeds);
        // Seed mutations with the quoted operator names used by the fixtures.
        const names = new Set<string>();
        function collectOperators(value: unknown) {
            if (!Array.isArray(value)) return;
            if (typeof value[0] === 'string') names.add(value[0]);
            value.forEach(collectOperators);
        }
        inputs.forEach(collectOperators);
        const dictionary = join(out, 'expression.dict');
        // The dictionary and the JSON expressions each require one layer of quoting.
        const entries = [...names].sort().map(name => JSON.stringify(JSON.stringify(name)));
        writeFileSync(dictionary, entries.join('\n') + '\n');
        args.push('-dict=' + dictionary);
    }
}
const run = spawnSync(
    binary,
    ['-artifact_prefix=' + out + '/', target === 'document' ? '-max_len=12' : '-max_len=4096', '-timeout=5', '-rss_limit_mb=512', ...args],
    {stdio: 'inherit', env},
);
if (run.error) throw run.error;
process.exitCode = run.status ?? 1;
