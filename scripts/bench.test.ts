import assert from 'node:assert/strict';
import {mkdirSync, mkdtempDisposableSync, readFileSync, writeFileSync} from 'node:fs';
import {tmpdir} from 'node:os';
import {join, resolve} from 'node:path';
import {test} from 'node:test';
import {changes, measurePairs, parse, prepare, report, samplesReport, signTest} from './bench.ts';

test('older plan APIs use the same workloads without changing the head benchmarks', () => {
    using temp = mkdtempDisposableSync(join(tmpdir(), 'ml-style-plan-api-'));
    const root = join(temp.path, 'old');
    mkdirSync(join(root, 'src/style/batch'), {recursive: true});
    for (const name of ['Cargo.toml', 'Cargo.lock', 'src/lib.rs']) writeFileSync(join(root, name), '');
    writeFileSync(join(root, 'src/style/batch/property.rs'), 'pub fn prepare_properties<K>() {}');
    const base = join(temp.path, 'base');
    const head = join(temp.path, 'head');
    prepare(root, base);
    prepare(resolve(import.meta.dirname, '..'), head);
    for (const file of ['styles.rs', 'tiles.rs', 'line_paint.rs']) {
        const old = readFileSync(join(base, 'benches', file), 'utf8');
        const current = readFileSync(join(head, 'benches', file), 'utf8');
        assert.match(old, /\.prepare_properties\(/);
        assert.doesNotMatch(old, /\.try_property_plan\b/);
        assert.match(current, /\.try_property_plan\(/);
        assert.equal(old.replaceAll('.prepare_properties(', '.try_property_plan('),
            current.replace(/(\.evaluate(?:_many)?\([^()\n]*\))\.unwrap\(\)/g, '$1'));
    }
});

test('spatial comparisons keep the coordinate-owning driver on older revisions', () => {
    using temp = mkdtempDisposableSync(join(tmpdir(), 'ml-style-spatial-api-'));
    const root = join(temp.path, 'old');
    mkdirSync(join(root, 'src'), {recursive: true});
    mkdirSync(join(root, 'benches'));
    for (const file of ['Cargo.toml', 'Cargo.lock', 'src/lib.rs']) writeFileSync(join(root, file), '');
    writeFileSync(join(root, 'benches/spatial.rs'), 'owned');
    const base = join(temp.path, 'base');
    const head = join(temp.path, 'head');
    prepare(root, base);
    prepare(resolve(import.meta.dirname, '..'), head);
    assert.equal(readFileSync(join(base, 'benches/spatial.rs'), 'utf8'), 'owned');
    assert.match(readFileSync(join(base, 'benches/styles.rs'), 'utf8'), /scan\.evaluate_many\(features, out\);/);
    assert.match(readFileSync(join(head, 'benches/styles.rs'), 'utf8'), /scan\.evaluate_many\(features, out\)\.unwrap\(\);/);
    assert.equal(readFileSync(join(base, 'tests/support/allocations.rs'), 'utf8'), readFileSync(join(head, 'tests/support/allocations.rs'), 'utf8'));
    assert.match(readFileSync(join(base, 'benches/boundary.rs'), 'utf8'), /\.evaluate\(None\)\);/);
    assert.match(readFileSync(join(head, 'benches/spatial.rs'), 'utf8'), /try_evaluate_spatial/);
});

test('prepare drops bench targets removed in head from base Cargo.toml', () => {
    using temp = mkdtempDisposableSync(join(tmpdir(), 'ml-style-removed-bench-'));
    const root = join(temp.path, 'old');
    mkdirSync(join(root, 'src'), {recursive: true});
    writeFileSync(join(root, 'src/lib.rs'), 'pub enum ScanError {}');
    writeFileSync(join(root, 'Cargo.lock'), '');
    writeFileSync(
        join(root, 'Cargo.toml'),
        '[package]\nname = "ml-style-vm"\n\n[[bench]]\nname = "compile"\nharness = false\n\n[[bench]]\nname = "removed_bench"\nharness = false\nrequired-features = ["internal-testing"]\n\n[[bench]]\nname = "tiles"\nharness = false\n',
    );
    const base = join(temp.path, 'base');
    prepare(root, base);
    const manifest = readFileSync(join(base, 'Cargo.toml'), 'utf8');
    assert.match(manifest, /name = "compile"/);
    assert.match(manifest, /name = "tiles"/);
    assert.doesNotMatch(manifest, /name = "removed_bench"/);
});

function samples(head: number, count = 20) {
    return Array.from({ length: 20 }, (_, i) => ({ base: 100, head: i < count ? head : 200 - head }));
}

test('the exact two-sided sign test drops ties and treats both directions equally', () => {
    assert.equal(signTest([0, 0]), 1);
    assert.equal(signTest([1, -1, 1, -1]), 1);
    assert.equal(signTest([0, 1, 1, 1, 1, 1]), 2 / 32);
    assert.equal(signTest([-1, -1, -1, -1, 1]), 12 / 32);
});

test('only significant slowdowns and speedups at or above the threshold are reported', () => {
    const results = new Map([
        ['default/faster', samples(95)],
        ['default/slower', samples(120, 19)],
        ['small', samples(104)],
        ['noisy', samples(150, 11)],
        ['spike', [...samples(100).slice(1), { base: 100, head: 10000 }]],
    ]);
    const {markdown, changed} = report(results, 'abc', 'def');
    assert.equal(changed, true);
    assert.match(markdown, /abc → def/);
    assert.match(markdown, /default\/slower.*\+20\.0% slower/);
    assert.match(markdown, /default\/faster.*-5\.0% faster/);
    assert.doesNotMatch(markdown, /small|noisy|spike/);
});

test('Holm correction includes all metrics across suites before filtering small effects', () => {
    const results = new Map([['default/possible', samples(110, 18)]]);
    assert.equal(changes(results).length, 1);
    for (let i = 0; i < 175; i++) results.set(`default/${i}`, samples(101, 10));
    assert.deepEqual(changes(results), []);
    results.set('default/consistent', samples(110, 19));
    assert.deepEqual(changes(results).map(r => r.name), ['default/consistent']);
});

test('time change is the median of paired percentages', () => {
    const pairs = [
        ...Array(10).fill({ base: 100, head: 110 }),
        ...Array(10).fill({ base: 1000, head: 1500 }),
    ];
    const [row] = changes(new Map([['test', pairs]]));
    assert.deepEqual([row.base, row.head, row.delta], [550, 805, 30]);
});

test('no significant change produces a neutral summary without a new comment', () => {
    const {markdown, changed} = report(new Map([['same', samples(100)]]));
    assert.equal(changed, false);
    assert.doesNotMatch(markdown, /same|\|/);
});

test('malformed, duplicate and missing measurements fail the comparison', () => {
    assert.deepEqual(parse('["within/Point",42.5]\n'), new Map([['within/Point', 42.5]]));
    for (const value of ['', 'invalid', '["a",0]', '["a",null]', '["a",1e999]', '["a|b",1]', '["a",1]\n["a",2]']) {
        assert.throws(() => parse(value));
    }
    assert.throws(() => changes(new Map([['missing', samples(120).slice(1)]])), /Incomplete/);
});

test('only gzip size changes of at least 1 KiB in either direction trigger a WASM comment', () => {
    const size = (delta: number) => report(new Map(), 'abc', 'def', [
        {mode: '-simd128', format: 'uncompressed', base: 8192, head: 16384},
        {mode: '+simd128', format: 'gzip -4', base: 102400, head: 102400 + delta},
    ]);
    assert.match(size(1024).markdown, /-simd128.*uncompressed.*8,192 B.*16,384 B/);
    assert.match(size(0).markdown, /gzip -4.*\n.*uncompressed/);
    assert.match(size(1024).markdown, /\+simd128.*gzip -4.*103,424 B/);
    assert.match(size(1024).markdown, /styles\.wasm.*102,400 B.*103,424 B.*\+1,024 B \(\+1\.00%\)/);
    assert.match(size(-1024).markdown, /-1,024 B \(-1\.00%\)/);
    for (const delta of [-1024, 1024]) assert.equal(size(delta).changed, true);
    for (const delta of [-1023, 0, 1023]) {
        assert.equal(size(delta).changed, false);
        assert.match(size(delta).markdown, /styles\.wasm/);
    }
    const native = new Map([['default/faster', samples(90)]]);
    assert.equal(report(native, 'abc', 'def', [{mode: '-simd128', format: 'uncompressed', base: 100, head: 100}]).changed, true);
});

test('automatic merging requires all native suites and both gzip sizes without regressions', () => {
    const times = new Map(['compile', 'evaluate', 'feature_ops', 'color', 'spatial'].map(s => [`default/${s}/case`, samples(100)]));
    const sizes = (['+simd128', '-simd128'] as const).map(mode => ({
        mode, format: 'gzip -4' as const, base: 8192, head: 8192,
    }));
    const passed = () => report(times, 'base', 'head', sizes).passed;
    assert.equal(passed(), true);
    times.set('default/evaluate/case', samples(80));
    sizes[0].head -= 1024;
    assert.equal(passed(), true);
    times.set('default/color/case', samples(105));
    assert.equal(passed(), false);
    times.set('default/color/case', samples(100));
    sizes[1].head += 1024;
    assert.equal(passed(), false);
    sizes[1].head--;
    assert.equal(passed(), true);
    assert.equal(report(times).passed, false);
    assert.equal(report(times, 'base', 'head', sizes.slice(1)).passed, false);
    times.delete('default/spatial/case');
    assert.equal(passed(), false);
});

test('WASM pairs alternate order, exclude warmups, and keep the highest measured page count', () => {
    const order: string[] = [];
    const run = (name: string, time: number) => {
        let n = 0;
        return () => {
            order.push(name);
            const i = n++;
            return {times: new Map([['tags/step/eval', i ? time : 9999]]), pages: i === 0 ? 100 : i === 5 ? 25 : 20};
        };
    };
    const sample = measurePairs('-simd128', run('base', 100), run('head', 120));
    assert.deepEqual(order, ['base', 'head', ...Array(10).fill(['base', 'head', 'head', 'base']).flat()]);
    assert.deepEqual(sample.memory, {mode: '-simd128', base: 25, head: 25});
    assert.deepEqual(sample.results.get('-simd128/tags/step/eval'), samples(120));
    const native = new Map(['compile', 'evaluate', 'feature_ops', 'color', 'spatial'].map(s => [`default/${s}/case`, samples(100)]));
    const sizes = (['+simd128', '-simd128'] as const).map(mode => ({
        mode, format: 'gzip -4' as const, base: 8192, head: 8192,
    }));
    const result = report(native, 'base', 'head', sizes, [sample]);
    assert.match(result.markdown, /-simd128\/tags\/step\/eval.*\+20.0% slower/);
    assert.equal(result.changed, true);
    assert.equal(result.passed, true);
    const raw = samplesReport({results: native, wasm: sizes, evaluation: [sample]});
    assert.deepEqual(raw.wasmNs['-simd128/tags/step/eval'], samples(120));
    assert.deepEqual(raw.nativeNs['default/color/case'], samples(100));
    assert.deepEqual(raw.wasmPages, [sample.memory]);
});

test('missing or unequal WASM cases cannot silently pass', () => {
    const run = (...keys: string[]) => () => ({times: new Map(keys.map(k => [k, 1])), pages: 20});
    assert.throws(() => measurePairs('+simd128', run(), run()), /empty/);
    assert.throws(() => measurePairs('+simd128', run('a'), run('b')), /Missing benchmark case/);
    assert.throws(() => measurePairs('+simd128', run('a'), run('a', 'b')), /Different/);
});
