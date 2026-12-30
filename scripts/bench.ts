// Run with Node.js 26 from a checkout of the pull request head.
import {execFileSync} from 'node:child_process';
import {appendFileSync, copyFileSync, cpSync, existsSync, mkdirSync, mkdtempDisposableSync, readFileSync, statSync, symlinkSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {wasmEnv, wasmModes, type WasmMode} from './wasm-build.ts';

const suites = ['compile', 'evaluate', 'feature_ops', 'color', 'spatial'];
const pairs = 20;
const headRoot = resolve(import.meta.dirname, '..');

// Use the same workloads on both revisions, but each crate's own sources and lockfile.
export function prepare(root: string, dir: string) {
    mkdirSync(dir);
    for (const file of ['Cargo.toml', 'Cargo.lock']) copyFileSync(join(root, file), join(dir, file));
    // Cargo resolves workspace members and declared examples even in a bench-only build.
    for (const subdir of ['cli', 'examples']) {
        if (existsSync(join(root, subdir))) symlinkSync(join(root, subdir), join(dir, subdir), 'dir');
    }
    // Wasm worker benchmarks count allocations using a shared test helper.
    if (existsSync(join(headRoot, 'tests/support'))) {
        mkdirSync(join(dir, 'tests'));
        symlinkSync(join(headRoot, 'tests/support'), join(dir, 'tests/support'), 'dir');
    }
    // The head benchmarks import ml_style_vm even when the base package predates the rename.
    // Before the scan API migration, the equivalent workloads used EvalCtx and Document.
    const legacy = root !== headRoot && /\bEvalCtx\b/.test(readFileSync(join(root, 'src/lib.rs'), 'utf8'));
    if (root !== headRoot && !legacy) appendFileSync(join(dir, 'Cargo.toml'), '\n[lib]\nname = "ml_style_vm"\n');
    symlinkSync(join(root, 'src'), join(dir, 'src'), 'dir');
    const benches = join(dir, 'benches');
    const property = join(root, 'src/style/batch/property.rs');
    const oldPlan = root !== headRoot && !legacy && existsSync(property) && /\bfn prepare_properties\b/.test(readFileSync(property, 'utf8'));
    const spatial = join(root, 'benches/spatial.rs');
    const oldSpatial = root !== headRoot && !legacy && !existsSync(join(root, 'src/spatial.rs')) && existsSync(spatial);
    const infallible = root !== headRoot && !legacy && !/\bScanError\b/.test(readFileSync(join(root, 'src/lib.rs'), 'utf8'));
    if (oldPlan || oldSpatial || infallible) {
        // Before try_property_plan the same call returned Option.
        // Adapt only the API spellings in a private copy of the head workloads.
        cpSync(join(headRoot, 'benches'), benches, {recursive: true});
        // The coordinate-owning benchmark measures the same fixtures with the old API.
        if (oldSpatial) {
            copyFileSync(spatial, join(benches, 'spatial.rs'));
        }
        // Filter and property evaluations returned bare values before spatial preflight.
        if (infallible) for (const name of ['styles', 'tiles', 'line_paint', 'boundary', 'renderer', 'zoom']) {
            const file = join(benches, name + '.rs');
            const source = readFileSync(file, 'utf8').replace(/(\.evaluate(?:_many)?\([^()\n]*\))\.unwrap\(\)/g, '$1');
            writeFileSync(file, source);
        }
        if (oldPlan) for (const name of ['styles.rs', 'tiles.rs', 'line_paint.rs']) {
            const file = join(benches, name);
            const source = readFileSync(file, 'utf8')
                .replaceAll('.try_property_plan(', '.prepare_properties(');
            writeFileSync(file, source);
        }
    } else {
        symlinkSync(join(legacy ? root : headRoot, 'benches'), benches, 'dir');
    }
    // Base's Cargo.toml may declare a bench target removed in head's benches/.
    if (root !== headRoot && !legacy) {
        const manifest = join(dir, 'Cargo.toml');
        const updated = readFileSync(manifest, 'utf8').replace(
            /\n?\[\[bench\]\]\n(?:(?!\[)[^\n]*\n)*/g,
            (block) => {
                const match = block.match(/^name\s*=\s*"([^"]+)"/m);
                if (!match) return block;
                return existsSync(join(benches, `${match[1]}.rs`)) || existsSync(join(benches, match[1], 'main.rs'))
                    ? block
                    : '';
            },
        );
        writeFileSync(manifest, updated);
    }
    return legacy;
}

export function build(dir: string, config: 'default' | WasmMode, evaluate = false, only?: string[]) {
    const wasm = config === '-simd128' || config === '+simd128';
    const targets = only ?? (wasm ? (evaluate ? ['styles', 'evaluate'] : ['styles']) : suites);
    const args = [
        'build', '--release', '--locked', '--manifest-path', join(dir, 'Cargo.toml'),
        '--target-dir', join(dir, 'target'), '--message-format=json',
        ...targets.flatMap(name => ['--bench', name]),
    ];
    if (wasm) {
        args.push('--target', 'wasm32-unknown-unknown');
        if (/^renderer\s*=/m.test(readFileSync(join(dir, 'Cargo.toml'), 'utf8'))) args.push('--features', 'renderer');
    }
    const output = execFileSync('cargo', args, {
        cwd: headRoot, encoding: 'utf8', stdio: ['ignore', 'pipe', 'inherit'],
        env: { ...(wasm ? wasmEnv(config) : process.env), ML_STYLE_BENCH_SAMPLE: '1' },
        maxBuffer: 16 * 1024 * 1024,
    });
    const binaries = new Map<string, string>();
    for (const line of output.trim().split('\n')) {
        const event = JSON.parse(line);
        if (event.reason === 'compiler-artifact' && event.target.kind.includes('bench') && event.executable) {
            binaries.set(event.target.name, event.executable);
        }
    }
    return targets.map(name => {
        const path = binaries.get(name);
        if (!path) throw new Error(`Missing benchmark executable for ${name}`);
        return path;
    });
}

export function parse(output: string) {
    const times = new Map<string, number>();
    for (const line of output.trim().split('\n')) {
        const row = JSON.parse(line);
        if (!Array.isArray(row) || row.length !== 2 || typeof row[0] !== 'string' ||
                !/^[a-zA-Z0-9_ /.-]{1,100}$/.test(row[0]) || times.has(row[0]) ||
                !Number.isFinite(row[1]) || row[1] <= 0) {
            throw new Error(`Invalid or duplicate benchmark result: ${line}`);
        }
        times.set(row[0], row[1]);
    }
    return times;
}

type Sample = { base: number, head: number };
type Results = Map<string, Sample[]>;
type WasmSize = Sample & {mode: WasmMode, format: 'gzip -4' | 'uncompressed'};

export function wasmSizes(path: string) {
    const raw = statSync(path).size;
    // Exclude filename and timestamp. Allow for gzip overhead on incompressible inputs.
    const gzip = execFileSync('gzip', ['-n', '-4', '-c', path], {maxBuffer: 2 * raw + 1024}).length;
    return {raw, gzip};
}

function run(path: string) {
    return parse(execFileSync(path, ['--bench'], { encoding: 'utf8' }));
}

// Instantiate afresh each round so module compilation and retained heap space
// do not enter the timed Rust loops. The module itself is warmed before sampling.
export function wasmRunner(path: string, now = () => performance.now()) {
    const module = new WebAssembly.Module(readFileSync(path));
    const decoder = new TextDecoder();
    return () => {
        const lines: string[] = [];
        const instance = new WebAssembly.Instance(module, {
            bench: {
                now,
                print_line(ptr: number, length: number) {
                    const memory = instance.exports.memory as WebAssembly.Memory;
                    lines.push(decoder.decode(new Uint8Array(memory.buffer, ptr, length)));
                },
            },
        });
        (instance.exports.run_benchmarks as () => void)();
        return {times: parse(lines.join('\n')), pages: (instance.exports.memory as WebAssembly.Memory).buffer.byteLength / 65536};
    };
}

export function measurePairs<T extends WasmMode | 'native'>(mode: T, before: ReturnType<typeof wasmRunner>, after: ReturnType<typeof wasmRunner>) {
    const results: Results = new Map();
    const memory = {mode, base: 0, head: 0};
    before();
    after();
    for (let i = 0; i < pairs; i++) {
        const [base, head] = i % 2 === 0 ? [before(), after()] : [after(), before()].reverse();
        memory.base = Math.max(memory.base, base.pages);
        memory.head = Math.max(memory.head, head.pages);
        if (!base.times.size || base.times.size !== head.times.size) throw new Error('Different or empty workloads');
        for (const [name, time] of base.times) {
            const key = `${mode}/${name}`;
            const value = head.times.get(name);
            if (value === undefined) throw new Error(`Missing benchmark case: ${key}`);
            const samples = results.get(key) ?? [];
            samples.push({base: time, head: value});
            results.set(key, samples);
        }
    }
    return {results, memory};
}

function measure(baseRoot: string) {
    const results: Results = new Map();
    using temp = mkdtempDisposableSync(join(tmpdir(), 'ml-style-bench-'));
    const baseDir = join(temp.path, 'base');
    const headDir = join(temp.path, 'head');
    const legacy = prepare(baseRoot, baseDir);
    prepare(headRoot, headDir);
    const config = 'default';
    const before = build(baseDir, config);
    const after = build(headDir, config);
    for (let i = 0; i < pairs; i++) {
        console.error(`${config} pair ${i + 1}/${pairs}`);
        for (const [j, suite] of suites.entries()) {
            // Always compare head to base, including when head ran first.
            const [baseTimes, headTimes] = i % 2 === 0
                ? [run(before[j]), run(after[j])]
                : [run(after[j]), run(before[j])].reverse();
            if (baseTimes.size !== headTimes.size) throw new Error(`Different case counts for ${suite}`);
            for (const [name, base] of baseTimes) {
                const metric = legacy && suite === 'compile' ? name.replace(/\/parse_with_diagnostics$/, '/validated_parse') : name;
                const key = `${config}/${suite}/${metric}`;
                const head = headTimes.get(metric);
                if (head === undefined) throw new Error(`Missing case: ${key}`);
                const samples = results.get(key) ?? [];
                samples.push({base, head});
                results.set(key, samples);
            }
        }
    }
    // Across the scan API migration, the styles harness also changes its entry points.
    const evaluation: ReturnType<typeof measurePairs>[] = [];
    const wasm = wasmModes.flatMap<WasmSize>(mode => {
        const [baseStyle, baseEval] = build(baseDir, mode, !legacy);
        const [headStyle, headEval] = build(headDir, mode, !legacy);
        const base = wasmSizes(baseStyle);
        const head = wasmSizes(headStyle);
        if (!legacy) {
            console.error(`Comparing WASM evaluation (${mode})`);
            evaluation.push(measurePairs(mode, wasmRunner(baseEval), wasmRunner(headEval)));
        }
        return [
            {mode, format: 'gzip -4', base: base.gzip, head: head.gzip},
            {mode, format: 'uncompressed', base: base.raw, head: head.raw},
        ];
    });
    return {results, wasm, legacy, evaluation};
}

function median(values: number[]) {
    values.sort((a, b) => a - b);
    const i = Math.floor(values.length / 2);
    return values.length % 2 ? values[i] : (values[i - 1] + values[i]) / 2;
}

// Exact two-sided sign test. Under the null, either sign is equally likely for non-ties.
export function signTest(deltas: number[]) {
    const up = deltas.filter(x => x > 0).length;
    const down = deltas.filter(x => x < 0).length;
    const n = up + down;
    let term = 1;
    let sum = 1;
    for (let k = 1; k <= Math.min(up, down); k++) {
        term *= (n - k + 1) / k;
        sum += term;
    }
    return Math.min(1, 2 * sum / 2 ** n);
}

export function changes(results: Results) {
    const rows = Array.from(results, ([name, samples]) => {
        if (samples.length !== pairs) throw new Error(`Incomplete samples for ${name}`);
        const deltas = samples.map(({base, head}) => 100 * (head - base) / base);
        return {
            name, base: median(samples.map(s => s.base)), head: median(samples.map(s => s.head)),
            delta: median(deltas), p: signTest(deltas),
        };
    });
    // Holm correction over the entire family, including small effects.
    rows.sort((a, b) => a.p - b.p);
    let adjusted = 0;
    for (const [i, row] of rows.entries()) {
        adjusted = Math.min(1, Math.max(adjusted, row.p * (rows.length - i)));
        row.p = adjusted;
    }
    return rows.filter(row => row.p <= 0.05 && Math.abs(row.delta) >= 5).sort((a, b) => b.delta - a.delta);
}

function duration(ns: number) {
    if (ns >= 1e6) return (ns / 1e6).toFixed(3) + ' ms';
    if (ns >= 1e3) return (ns / 1e3).toFixed(3) + ' µs';
    return ns.toFixed(2) + ' ns';
}

export function timingTable(results: Results, base: string, head: string, title: string) {
    const rows = changes(results);
    const lines = [
        '## ' + title,
        '',
        `${base} → ${head} · ${pairs} pairs · ${results.size} metrics · ≥5% median paired time change and Holm-adjusted two-sided sign test p ≤ 0.05`,
        '',
    ];
    if (!rows.length) {
        lines.push('No changes met both thresholds.');
    } else {
        lines.push(
            '| Configuration / benchmark | Base median | Head median | Time change | Adjusted p |',
            '|---|---:|---:|---:|---:|',
        );
        for (const {name, base, head, delta, p} of rows) {
            const change = delta > 0 ? `+${delta.toFixed(1)}% slower` : `${delta.toFixed(1)}% faster`;
            lines.push(`| \`${name}\` | ${duration(base)} | ${duration(head)} | ${change} | ${p.toPrecision(2)} |`);
        }
    }
    return {lines, rows};
}

export function report(results: Results, base = 'Base', head = 'Head', wasm?: WasmSize[], evaluation: ReturnType<typeof measurePairs>[] = []) {
    const {lines, rows} = timingTable(results, base, head, 'Native benchmarks');
    let changed = rows.length > 0;
    if (evaluation.length) {
        const samples = new Map(evaluation.flatMap(e => [...e.results]));
        const timing = timingTable(samples, base, head, 'WASM expression benchmarks (informational)');
        lines.push('', ...timing.lines, '', '| Peak linear memory (64 KiB pages) | Base | Head |', '|---|---:|---:|');
        for (const {memory} of evaluation) {
            lines.push(`| \`${memory.mode}\` | ${memory.base} | ${memory.head} |`);
            changed ||= memory.base !== memory.head;
        }
        changed ||= timing.rows.length > 0;
    }
    if (wasm?.length) {
        const bytes = (n: number) => n.toLocaleString('en-US') + ' B';
        lines.push(
            '', '## WASM binary size', '',
            '| Release benchmark | Format | Base | Head | Size change |',
            '|---|---|---:|---:|---:|',
        );
        const compressed = wasm.filter(row => row.format === 'gzip -4');
        const raw = wasm.filter(row => row.format === 'uncompressed');
        for (const {mode, format, base, head} of [...compressed, ...raw]) {
            const delta = head - base;
            const sign = delta > 0 ? '+' : '';
            lines.push(
                '| `styles.wasm` (`' + mode + '`) | ' + format + ' | ' + bytes(base) + ' | ' + bytes(head) +
                    ' | ' + sign + bytes(delta) + ' (' + sign + (100 * delta / base).toFixed(2) + '%) |',
            );
            changed ||= format === 'gzip -4' && Math.abs(delta) >= 1024;
        }
    }
    // A missing comparison must never count as evidence for automatic merging.
    const passed = suites.every(suite => Array.from(results.keys()).some(key => key.startsWith(`default/${suite}/`))) &&
        !rows.some(row => row.delta > 0) &&
        wasmModes.every(mode => {
            const sizes = wasm?.filter(row => row.mode === mode && row.format === 'gzip -4');
            return sizes?.length === 1 && sizes[0].base > 0 && sizes[0].head > 0 &&
                sizes[0].head - sizes[0].base < 1024;
        });
    return { passed, markdown: lines.join('\n') + '\n', changed };
}

export function samplesReport({results, wasm, evaluation}: Pick<ReturnType<typeof measure>, 'results' | 'wasm' | 'evaluation'>) {
    return {
        nativeNs: Object.fromEntries(results),
        wasmNs: Object.fromEntries(evaluation.flatMap(e => [...e.results])),
        wasmPages: evaluation.map(e => e.memory),
        wasmBytes: wasm,
    };
}

if (import.meta.main) {
    if (process.argv.length !== 3) throw new Error('Usage: node scripts/bench.ts <base-checkout>');
    const {results, wasm, legacy, evaluation} = measure(resolve(process.argv[2]));
    const {markdown: summary, changed, passed} = report(results, process.env.BASE_SHA?.slice(0, 10), process.env.HEAD_SHA?.slice(0, 10), wasm, evaluation);
    const markdown = legacy ? summary + '\nThe base uses its pre-migration benchmark harness. WASM size changes include the switch from dedicated renderer APIs to scans.\n' : summary;
    if (process.env.ML_STYLE_BENCH_RESULTS) {
        const samples = samplesReport({results, wasm, evaluation});
        writeFileSync(process.env.ML_STYLE_BENCH_RESULTS, JSON.stringify({...samples, baseSha: process.env.BASE_SHA, headSha: process.env.HEAD_SHA,
            rustc: execFileSync('rustc', ['-Vv'], {encoding: 'utf8'}), node: process.version,
            pairOrder: 'base first on even zero-based indices'}) + '\n');
    }
    console.log(markdown);
    const {GITHUB_STEP_SUMMARY, GITHUB_OUTPUT} = process.env;
    if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, markdown);
    if (GITHUB_OUTPUT) appendFileSync(GITHUB_OUTPUT, `report=${JSON.stringify(markdown)}\nchanged=${changed}\npassed=${passed && !legacy}\n`);
}
