import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {existsSync, readFileSync} from 'node:fs';
import {posix as path} from 'node:path';
import {test} from 'node:test';

const INDEXED_DIRS = ['docs/issues/', 'docs/measurements/', 'docs/render/integration/'];
const CONCEPT_DIRS = ['docs/adr/', 'docs/render/measurements/', ...INDEXED_DIRS];
const NON_CONCEPT_FILES = new Set(INDEXED_DIRS.map((dir) => dir + 'README.md'));
const OKF_TYPES = new Set(['ADR', 'Issue', 'Measurement']);
const OKF_STATUSES = new Set(['draft', 'stable', 'deprecated']);

// Extract top-level scalar fields from a leading YAML frontmatter block.
// Unknown keys are ignored to follow OKF v0.3's forgiving-consumer rule.
function splitFrontmatter(markdown) {
    const match = markdown.match(/^---\r?\n([\s\S]*?)\r?\n---(?:\r?\n|$)/);
    if (!match) return {frontmatter: null, body: markdown, bodyLineOffset: 0};
    const fields = new Map();
    for (const line of match[1].split(/\r?\n/)) {
        const kv = line.match(/^([A-Za-z0-9_-]+):\s*(.*)$/);
        if (kv) {
            let value = kv[2].trim();
            if ((value.startsWith('"') && value.endsWith('"')) || (value.startsWith("'") && value.endsWith("'"))) {
                value = value.slice(1, -1);
            }
            fields.set(kv[1], value);
        }
    }
    const bodyLineOffset = match[0].split(/\r?\n/).length - 1;
    return {frontmatter: fields, body: markdown.slice(match[0].length), bodyLineOffset};
}

// The guides use ATX headings and inline Markdown links. Keep examples in
// code spans and fenced blocks (and YAML frontmatter) out of the link graph.
function parse(markdown) {
    const {frontmatter, body, bodyLineOffset} = splitFrontmatter(markdown);
    const anchors = new Set();
    const links = [];
    let fence;
    for (const [i, line] of body.split(/\r?\n/).entries()) {
        const marker = line.match(/^\s*(`{3,}|~{3,})/)?.[1];
        if (fence) {
            if (marker?.startsWith(fence) && line.trim() === marker) fence = undefined;
            continue;
        }
        if (marker) {
            fence = marker;
            continue;
        }
        const heading = line.match(/^#{1,6}\s+(.+)/)?.[1];
        if (heading) {
            const slug = heading.replace(/\s+#+\s*$/, '').replace(/\[([^\]]*)\]\([^)]+\)/g, '$1').trim().toLowerCase()
                .replace(/[^\p{L}\p{M}\p{N}_ -]/gu, '').replaceAll(' ', '-');
            let id = slug;
            for (let n = 1; anchors.has(id); n++) id = `${slug}-${n}`;
            anchors.add(id);
        }
        const prose = line.replace(/(`+).*?\1/g, '');
        for (const [, url] of prose.matchAll(/\]\(([^)\s]+)(?:\s+"[^"]*")?\)/g)) {
            if (!/^(?:[a-z][\w+.-]*:|\/\/)/i.test(url)) links.push({url, line: i + 1 + bodyLineOffset});
        }
    }
    return {frontmatter, anchors, links};
}

function check(pages, files) {
    const errors = [];
    const graph = new Map();
    for (const [file, page] of pages) {
        const targets = new Set();
        graph.set(file, targets);
        for (const {url, line} of page.links) {
            const where = `${file}:${line}`;
            let target;
            let anchor;
            try {
                const [href, fragment = ''] = url.split('#');
                const name = decodeURIComponent(href.split('?')[0]);
                target = name ? path.join(path.dirname(file), name) : file;
                anchor = decodeURIComponent(fragment);
            } catch {
                errors.push(`${where} invalid URL encoding in ${url}`);
                continue;
            }
            const index = path.join(target, 'README.md');
            if (pages.has(index)) target = index;
            if (!files.has(target)) {
                errors.push(`${where} missing target ${url}`);
            } else if (anchor && pages.has(target) && !pages.get(target).anchors.has(anchor)) {
                errors.push(`${where} missing heading ${url}`);
            }
            targets.add(target);
        }
    }

    const reachable = new Set(['README.md']);
    for (const file of reachable) {
        for (const target of graph.get(file) ?? []) reachable.add(target);
    }
    for (const file of pages.keys()) {
        if (!file.startsWith('docs/')) continue;
        if (!reachable.has(file)) errors.push(`${file} is unreachable from README.md`);
        for (const dir of INDEXED_DIRS) {
            const index = dir + 'README.md';
            if (file.startsWith(dir) && file !== index && !graph.get(index)?.has(file)) {
                errors.push(`${index} needs a link to ${file}`);
            }
        }
        if (CONCEPT_DIRS.some((dir) => file.startsWith(dir)) && !NON_CONCEPT_FILES.has(file)) {
            const fm = pages.get(file).frontmatter;
            if (!fm || !fm.get('type')) {
                errors.push(`${file} needs OKF frontmatter with a non-empty type`);
            } else if (!OKF_TYPES.has(fm.get('type'))) {
                errors.push(`${file} has invalid OKF type ${fm.get('type')}`);
            } else if (!fm.get('title') || !fm.get('status')) {
                errors.push(`${file} needs an OKF title and status`);
            } else if (!OKF_STATUSES.has(fm.get('status'))) {
                errors.push(`${file} has invalid OKF status ${fm.get('status')}`);
            }
        }
    }
    return errors;
}

test('documentation links and indexes', () => {
    // Include new documents and skip old paths during an unstaged move.
    const paths = execFileSync('git', ['ls-files', '-z', '--cached', '--others', '--exclude-standard'], {encoding: 'utf8'});
    const files = new Set(paths.split('\0').filter((file) => file && existsSync(file)));
    const pages = new Map();
    for (const file of files) {
        if (file === 'README.md' || file === 'CHANGELOG.md' || /^docs\/.*\.md$/.test(file)) {
            pages.set(file, parse(readFileSync(file, 'utf8')));
        }
    }
    const errors = check(pages, files);
    assert.equal(errors.length, 0, errors.join('\n'));
});

test('local links, repeated headings and examples', () => {
    const pages = new Map([
        ['README.md', parse('[guide](docs/#filterplan-inputs)\n[web](https://example.org/)\n[old](docs/#old)')],
        ['docs/README.md', parse([
            '## `FilterPlan` inputs ##', '## FilterPlan inputs', '[second](#filterplan-inputs-1)',
            '~~~md', '## Example', '[example](missing.md)', '~~~', '`[ignored](missing.md)`',
            '[bad](#example)', '[missing](../gone.md)', '[asset](image%20file.png)',
        ].join('\n'))],
    ]);
    assert.deepEqual(check(pages, new Set([...pages.keys(), 'docs/image file.png'])), [
        'README.md:3 missing heading docs/#old',
        'docs/README.md:9 missing heading #example',
        'docs/README.md:10 missing target ../gone.md',
    ]);
});

test('a reachable record still needs a direct index entry', () => {
    const pages = new Map([
        ['README.md', parse('[index](docs/measurements/) [run](docs/measurements/run/)')],
        ['docs/measurements/README.md', parse('')],
        ['docs/measurements/run/README.md', parse('---\ntype: Measurement\ntitle: Run\nstatus: stable\n---\n')],
        ['docs/orphan.md', parse('[self](orphan.md)')],
    ]);
    assert.deepEqual(check(pages, new Set(pages.keys())), [
        'docs/measurements/README.md needs a link to docs/measurements/run/README.md',
        'docs/orphan.md is unreachable from README.md',
    ]);
});

test('OKF frontmatter validation and heading/link parsing', () => {
    const pages = new Map([
        ['README.md', parse('[good](docs/adr/0001-ok.md) [bad](docs/adr/0002-bad.md) [issues](docs/issues/README.md)')],
        ['docs/adr/0001-ok.md', parse('---\ntype: ADR\ntitle: Real heading\nstatus: stable\nx-custom: ignored\n# ignored heading\n---\n\n# Real heading\n')],
        ['docs/adr/0002-bad.md', parse('---\ntype: ADR\ntitle: Bad\nstatus: invalid\n---\n\n[broken](#nope)\n')],
        ['docs/issues/README.md', parse('[open](open.md)')],
        ['docs/issues/open.md', parse('# Missing frontmatter\n')],
    ]);
    assert.deepEqual(check(pages, new Set(pages.keys())), [
        'docs/adr/0002-bad.md:7 missing heading #nope',
        'docs/adr/0002-bad.md has invalid OKF status invalid',
        'docs/issues/open.md needs OKF frontmatter with a non-empty type',
    ]);
});

test('renderer records use the repository OKF fields', () => {
    const pages = new Map([
        ['README.md', parse('[reports](docs/render/integration/)')],
        ['docs/render/integration/README.md', parse('[run](run.md) [issue](issue.md)')],
        ['docs/render/integration/run.md', parse('---\ntype: Report\n---\n')],
        ['docs/render/integration/issue.md', parse('---\ntype: Issue\n---\n')],
    ]);
    assert.deepEqual(check(pages, new Set(pages.keys())), [
        'docs/render/integration/run.md has invalid OKF type Report',
        'docs/render/integration/issue.md needs an OKF title and status',
    ]);
});
