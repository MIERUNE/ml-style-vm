"""Check a bot's proposed files as data, using only the base checkout's tools."""
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib


def require(ok, message):
    if not ok:
        raise ValueError(message)


def version(value):
    require(re.fullmatch(r'(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)', value), 'Expected stable version')
    return tuple(map(int, value.split('.')))


def bump(old, new):
    a, b = version(old), version(new)
    require(a < b and a[0] == b[0], 'Only patch and minor updates qualify')


def check_manifest(old, new):
    # Keep dependency names, registry, path, features and all non-dependency fields intact.
    for section in ('dependencies', 'dev-dependencies', 'build-dependencies'):
        for name, before in old.get(section, {}).items():
            after = new[section][name]
            if before == after:
                continue
            if isinstance(before, dict):
                bump(before['version'], after['version'])
                before['version'] = after['version']
            else:
                bump(before, after)
                old[section][name] = after
    require(old == new, 'Manifest changes outside existing dependency versions')


def check_lock(old, new):
    # Fail closed on ambiguous package identities, registry changes or new crates.
    def packages(lock):
        rows = lock.pop('package')
        by_name = {p['name']: p for p in rows}
        require(len(rows) == len(by_name), 'Ambiguous lockfile package')
        return by_name

    before, after = packages(old), packages(new)
    require(before.keys() == after.keys() and old == new, 'Lockfile package set or format changed')
    updated = False
    for name, a in before.items():
        b = after[name]
        if a == b:
            continue
        require(a.get('source') == 'registry+https://github.com/rust-lang/crates.io-index', 'Not a crates.io update')
        bump(a.pop('version'), b.pop('version'))
        require(a.pop('checksum') != b.pop('checksum') and a == b, 'Unexpected lockfile changes')
        updated = True
    require(updated, 'No dependency upgrade')


def run(*args, cwd=None):
    return subprocess.check_output(args, cwd=cwd)


def check_style(base, read, upstream, branch):
    pin = 'reference/style-spec.json'
    old, new = json.loads((base / pin).read_bytes()), json.loads(read(pin))
    rev = new['revision']
    require(re.fullmatch('[0-9a-f]{40}', rev) and branch == 'automation/style-spec-' + rev, 'Wrong revision')
    require(new.keys() == old.keys() and version(old['version']) < version(new['version']), 'Unexpected release')
    run('git', 'merge-base', '--is-ancestor', old['revision'], rev, cwd=upstream)
    run('git', 'merge-base', '--is-ancestor', rev, 'origin/main', cwd=upstream)
    pkg = json.loads(run('git', 'show', rev + ':package.json', cwd=upstream))
    require(pkg['version'] == new['version'], 'Upstream version mismatch')
    reference = run('git', 'show', rev + ':src/reference/v8.json', cwd=upstream)
    require(read('reference/v8.json') == reference, 'Unexpected specification')
    for doc in ('docs/compatibility.md', 'docs/development.md'):
        require(read(doc) == (base / doc).read_bytes().replace(old['revision'].encode(), rev.encode()), doc)
    for name in ('validation', 'named-colors', 'color-spaces', 'migrate', 'layout-groups', 'filter-results'):
        path = 'tests/compatibility/' + name + '.json'
        require(read(path) == (base / path).read_bytes().replace(old['version'].encode(), new['version'].encode(), 1),
                'Changed JS oracle results need review')

    # No npm install, JS oracle, or script from the PR in this job.
    tests = 'test/integration/expression/tests'
    run('git', 'checkout', rev, '--', tests, cwd=upstream)
    directory = upstream / tests
    require(not any(p.is_symlink() for p in directory.rglob('*')), 'Unexpected upstream symlink')
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / 'reference').mkdir()
        (root / 'reference/v8.json').write_bytes(reference)
        (root / 'reference/compatibility.json').write_bytes((base / 'reference/compatibility.json').read_bytes())
        for path, script, args in [
            ('tests/expressions.json', 'collect-tests.ts', [directory]),
            ('src/keys.rs', 'gen-property-keys.ts', ['reference/v8.json']),
            ('src/style/rules.json', 'validation-rules.ts', ['reference/v8.json']),
            ('src/style/compatibility.rs', 'gen-compatibility.ts', []),
        ]:
            require(read(path) == run('node', base / 'scripts' / script, *args, cwd=root), path)


def verify(base, sha, branch, upstream):
    def read(path):
        return run('git', 'show', sha + ':' + path, cwd=base)

    require(run('git', 'rev-parse', sha + '^', cwd=base) == run('git', 'rev-parse', 'HEAD', cwd=base),
            'Expected one bot commit on the tested base')
    diff = run('git', 'diff', '--raw', 'HEAD', sha, cwd=base).splitlines()
    require(diff and all(row.startswith(b':100644 100644 ') for row in diff), 'Regular file edits only')
    if branch.startswith('dependabot/'):
        for path in ('Cargo.toml', 'cli/Cargo.toml', 'Cargo.lock'):
            check = check_lock if path == 'Cargo.lock' else check_manifest
            check(tomllib.loads((base / path).read_text()), tomllib.loads(read(path).decode()))
    else:
        check_style(base, read, upstream, branch)


if __name__ == '__main__':
    verify(Path.cwd(), sys.argv[1], sys.argv[2], Path(sys.argv[3]).resolve())
