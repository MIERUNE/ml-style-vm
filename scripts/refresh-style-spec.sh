#!/usr/bin/env bash
# Run in a clean checkout. The package supplies the JS oracle and the source
# checkout supplies the expression fixtures omitted from the npm distribution.
set -euo pipefail
spec=${1:?expected Style Spec checkout}
pkg=${2:?expected installed Style Spec package}
version=$(node -p 'require(require("node:path").resolve(process.argv[1], "package.json")).version' "$pkg")
revision=$(git -C "$spec" rev-parse HEAD)
cmp "$spec/src/reference/v8.json" "$pkg/src/reference/v8.json"

node scripts/collect-tests.ts "$spec/test/integration/expression/tests" > tests/expressions.json
cp "$spec/src/reference/v8.json" reference/v8.json
node scripts/gen-property-keys.ts reference/v8.json > src/keys.rs
node scripts/validation-rules.ts reference/v8.json > src/style/rules.json
node scripts/gen-compatibility.ts > src/style/compatibility.rs
node scripts/validation-fixtures.ts "$pkg" "$spec" > tests/compatibility/validation.json
node scripts/named-colors.mjs "$pkg" > tests/compatibility/named-colors.json
node scripts/color-spaces.mjs "$pkg" > tests/compatibility/color-spaces.json
node scripts/migrate-oracle.mjs "$pkg" > tests/compatibility/migrate.json
node scripts/layout-groups.mjs "$pkg" > tests/compatibility/layout-groups.json
node scripts/filter-results.ts "$pkg" > tests/compatibility/filter-results.json

node --input-type=module - "$version" "$revision" <<'JS'
import {readFileSync, writeFileSync} from 'node:fs';
const [version, revision] = process.argv.slice(2);
const pin = 'reference/style-spec.json';
const old = JSON.parse(readFileSync(pin));
for (const file of ['docs/development.md', 'docs/compatibility.md']) {
    const source = readFileSync(file, 'utf8');
    if (!source.includes(old.revision)) throw Error('Missing upstream link in ' + file);
    writeFileSync(file, source.replaceAll(old.revision, revision));
}
writeFileSync(pin, JSON.stringify({version, revision}, null, 2) + '\n');
JS
