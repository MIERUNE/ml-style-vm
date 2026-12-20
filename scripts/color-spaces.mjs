// Regenerate with a local @maplibre/maplibre-gl-style-spec installation.
// Usage: node scripts/color-spaces.mjs PATH_TO_STYLE_SPEC > tests/compatibility/color-spaces.json
import {readFileSync} from 'node:fs';
import {createRequire} from 'node:module';
import {resolve} from 'node:path';

const dir = resolve(process.argv[2]);
const version = JSON.parse(readFileSync(resolve(dir, 'package.json'), 'utf8')).version;
const {Color} = createRequire(import.meta.url)(dir);

const inputs = [
    '#000',
    '#fff',
    '#f0a',
    '#0f8c',
    '#123456',
    '#12345680',
    'transparent',
    'rebeccapurple',
    'rgb(255, 0, 0)',
    'rgba(255, 128, 0, 0.5)',
    'rgb(100% 0% 50% / 25%)',
    'hsl(120, 100%, 50%)',
    'hsla(240deg, 100%, 50%, 0.4)',
    'hsl(0.5turn 80% 40% / 60%)',
    'lab(50% 40 59.5)',
    'lab(75 -30 45 / 50%)',
    'lch(52.2% 72.2 50)',
    'lch(80 60 220deg / 40%)',
    'oklab(0.65 -0.18 0.12 / 60%)',
    'oklab(59% 0.1 -0.1)',
    'oklch(0.7 0.25 150 / 80%)',
    'oklch(70% 0.35 30 / 90%)',
    'oklch(0.85 0.15 0.75turn)',
    'oklch(0.5 0.5 150 / 80%)',
    'oklch(70% 25% .5turn / none)',
    'color(display-p3 1 0 0)',
    'color(display-p3 0 1 0)',
    'color(display-p3 0 0 1)',
    'color(display-p3 1 0.85 0 / 50%)',
    'color(display-p3 1 0 0 / 0)',
    'color(display-p3 none 0 1 / 120%)',
    'color(display-p3 1.5 -0.2 0.5 / 25%)',
    // Unsupported or invalid color forms must be rejected consistently.
    'rgb(none 128 255 / 80%)',
    'hwb(120 10% 20%)',
    'color(srgb 0.2 0.4 0.8)',
    'color(rec2020 0.9 0.2 0.1)',
    'color(xyz 0.3 0.4 0.2)',
];

const parse = inputs.map(input => {
    const color = Color.parse(input);
    return color
        ? {
              input,
              rgba: color.rgb,
              premultiplied: [color.r, color.g, color.b, color.a],
              display_p3: color.displayP3,
          }
        : {input, valid: false};
});

const pairs = [
    ['rgb(255 0 0)', 'rgb(0 0 255)'],
    ['rgb(255 0 0 / 20%)', 'rgb(0 255 0 / 80%)'],
    ['color(display-p3 1 0 0)', 'color(display-p3 0 1 0)'],
    ['oklch(0.7 0.25 30)', 'oklch(0.7 0.25 330)'],
    ['transparent', 'rgb(0 128 255)'],
    ['oklab(0.65 -0.18 0.12 / 50%)', 'oklab(0.85 0.15 -0.1 / 100%)'],
];

const spaces = ['rgb', 'lab', 'hcl', 'oklab', 'oklch'];
const interpolate = [];
for (const [from, to] of pairs) {
    const a = Color.parse(from);
    const b = Color.parse(to);
    for (const space of spaces) {
        for (const t of [0, 0.25, 0.5, 0.75, 1]) {
            const c = Color.interpolate(a, b, t, space);
            interpolate.push({
                from,
                to,
                space,
                t,
                rgba: c.rgb,
                premultiplied: [c.r, c.g, c.b, c.a],
                display_p3: c.displayP3,
            });
        }
    }
}

console.log(
    `{\n  "version": ${JSON.stringify(version)},\n  "parse": [\n    ${parse.map(x => JSON.stringify(x)).join(',\n    ')}\n  ],\n  "interpolate": [\n    ${interpolate.map(x => JSON.stringify(x)).join(',\n    ')}\n  ]\n}`,
);
