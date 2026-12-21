import assert from 'node:assert/strict';
import {execFileSync} from 'node:child_process';
import {readFileSync} from 'node:fs';
import {posix as path} from 'node:path';
import {test} from 'node:test';

// The guides use ATX headings and inline Markdown links. Keep examples in
// code spans and fenced blocks out of the link graph.
function parse(markdown) {
    const anchors = new Set();
    const links = [];
    let fence;
    for (const [i, line] of markdown.split(/\r?\n/).entries()) {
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
            if (!/^(?:[a-z][\w+.-]*:|\/\/)/i.test(url)) links.push({url, line: i + 1});
        }
    }
    return {anchors, links};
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
        for (const dir of ['docs/issues/', 'docs/measurements/']) {
            const index = dir + 'README.md';
            if (file.startsWith(dir) && file !== index && !graph.get(index)?.has(file)) {
                errors.push(`${index} needs a link to ${file}`);
            }
        }
    }
    return errors;
}

test('documentation links and indexes', () => {
    const files = new Set(execFileSync('git', ['ls-files', '-z'], {encoding: 'utf8'}).split('\0').filter(Boolean));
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
        ['docs/measurements/run/README.md', parse('')],
        ['docs/orphan.md', parse('[self](orphan.md)')],
    ]);
    assert.deepEqual(check(pages, new Set(pages.keys())), [
        'docs/measurements/README.md needs a link to docs/measurements/run/README.md',
        'docs/orphan.md is unreachable from README.md',
    ]);
});
