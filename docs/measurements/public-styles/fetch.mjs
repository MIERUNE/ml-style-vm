// Download the styles in styles.csv and check their digests. See README.md.
// node docs/measurements/public-styles/fetch.mjs OUTPUT_DIR
import { createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';

const out = process.argv[2];
if (!out) throw new Error('usage: fetch.mjs OUTPUT_DIR');
await mkdir(out, { recursive: true });

async function load(url) {
    if (!url.startsWith('npm:')) {
        const response = await fetch(url, { signal: AbortSignal.timeout(60_000) });
        if (!response.ok) throw new Error(`HTTP ${response.status}`);
        return Buffer.from(await response.arrayBuffer());
    }
    // Protomaps publishes a generator. The endpoints are placeholders.
    const { layers, namedFlavor } = await import('@protomaps/basemaps');
    return Buffer.from(
        JSON.stringify({
            version: 8,
            sources: { protomaps: { type: 'vector', url: 'https://example.com/tiles.json' } },
            glyphs: 'https://example.com/{fontstack}/{range}.pbf',
            sprite: 'https://example.com/sprite',
            layers: layers('protomaps', namedFlavor('light'), { lang: 'en' }),
        }),
    );
}

const rows = (await readFile(new URL('styles.csv', import.meta.url), 'utf8')).trim().split('\n').slice(1);
await Promise.all(
    rows.map(async (row) => {
        const [name, sha256, url] = row.split(',');
        try {
            const body = await load(url);
            await writeFile(join(out, `${name}.json`), body);
            if (createHash('sha256').update(body).digest('hex') !== sha256) console.log(`${name}: changed since the survey`);
        } catch (error) {
            console.log(`${name}: ${error.message}`);
            process.exitCode = 1;
        }
    }),
);
