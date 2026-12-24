// Arguments are the installed style-spec directory and two native probe executables.
import {spawnSync} from 'node:child_process';
import {resolve} from 'node:path';
import {pathToFileURL} from 'node:url';

const [pkg, baseline, localized] = process.argv.slice(2);
const {createExpression} = await import(pathToFileURL(resolve(pkg, 'dist/index.mjs')));
const locales = ['de-DE', 'fr-FR', 'ja-JP', 'sv-SE', 'hi-IN', 'en-IN', 'ar-EG', 'bn-BD', 'zh-CN', 'es-ES',
    'de-CH', 'en-GB', 'ko-KR', 'es-MX', 'ru-RU', 'pt-BR', 'tr-TR', 'fa-IR', 'en-US', 'zz-ZZ'];
const currencies = ['EUR', 'USD', 'JPY', 'kwd', 'ZZZ'];
const units = ['percent', 'meter', 'liter', 'gram', 'kilogram', 'hour', 'day', 'microsecond', 'millisecond',
    'month', 'year', 'week', 'second', 'nanosecond', 'minute', 'kilometer', 'kilometer-per-hour', 'celsius'];
const expressions = locales.flatMap(locale => [
    [1234567.89, {}], [-12345.6, {}], [0, {}], [-1.005, {'min-fraction-digits': 2, 'max-fraction-digits': 2}],
    ...currencies.flatMap(currency => [[1234.567, {currency}], [-1234.567, {currency, 'max-fraction-digits': 1}]]),
    ...units.map(unit => [1234.567, {unit}])
].map(([value, options]) => ['number-format', value, {locale, ...options}]));

const expected = expressions.map(expression => {
    const result = createExpression(expression, 'test', {type: 'string'});
    if (result.result !== 'success') throw new Error(JSON.stringify(result.value));
    return result.value.evaluateWithoutErrorHandling({zoom: 0});
});
const input = expressions.map(expr => JSON.stringify(expr)).join('\n');
function run(path) {
    const result = spawnSync(path, [], {input, encoding: 'utf8', stdio: ['pipe', 'pipe', 'inherit']});
    if (result.status !== 0) throw new Error(`Failed to run ${path}`);
    const lines = result.stdout.trim().split('\n');
    if (lines.length !== expressions.length) throw new Error('Unexpected result count');
    return lines.map(line => JSON.parse(line));
}
const before = run(baseline);
const after = run(localized);
const stats = {};
for (const [i, [, , {currency, unit}]] of expressions.entries()) {
    const key = currency ? 'currency' : unit ? 'unit' : 'decimal';
    const row = stats[key] ??= {total: 0, baseline: 0, localized: 0, regressions: 0};
    row.total++;
    if (before[i] === expected[i]) row.baseline++;
    if (after[i] === expected[i]) row.localized++;
    if (before[i] === expected[i] && after[i] !== expected[i]) row.regressions++;
}
console.table(stats);
