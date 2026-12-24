#!/usr/bin/env python3
"""Validate docs/ with the official Open Knowledge Format (OKF) validator.

Fetches the pinned revision of open-knowledge-format/open-knowledge-format into
a temporary directory (outside the working tree) and runs its reference
validate.py against the docs/ bundle. Fails on any conformance error or any
warning other than W120 (non-concept Markdown files without frontmatter, which
are allowed for guides and directory READMEs).
"""

from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

OKF_REPO = "https://github.com/open-knowledge-format/open-knowledge-format.git"
OKF_REV = "dfef2d1572aba0f9a1b7d305f6cf02836b62cce1"  # v0.3
OKF_VALIDATOR = "skills/okf-generate/scripts/validate.py"
ALLOWED_WARNINGS = frozenset({"W120"})


def fetch_validator(tmpdir: Path) -> Path:
    env = {**os.environ, "GIT_CONFIG_GLOBAL": os.devnull}
    git = lambda *args: subprocess.run(
        ["git", *args], cwd=tmpdir, env=env, check=True, capture_output=True, text=True
    )
    git("init", "-q")
    git("remote", "add", "origin", OKF_REPO)
    git("fetch", "--depth", "1", "origin", OKF_REV)
    git("checkout", "-q", "FETCH_HEAD", "--", OKF_VALIDATOR)
    return tmpdir / OKF_VALIDATOR


def run_validator(validator: Path, bundle: Path) -> int:
    proc = subprocess.run(
        [sys.executable, str(validator), str(bundle), "--json"],
        capture_output=True,
        text=True,
    )
    if proc.returncode == 2:
        sys.stderr.write(proc.stderr)
        return 2
    try:
        report = json.loads(proc.stdout)
    except json.JSONDecodeError as exc:
        sys.stderr.write(f"Failed to parse OKF validator JSON output: {exc}\n")
        if proc.stderr:
            sys.stderr.write(proc.stderr)
        return 2

    failures = [
        f
        for f in report.get("findings", [])
        if f.get("level") == "error"
        or (f.get("level") == "warning" and f.get("code") not in ALLOWED_WARNINGS)
    ]
    for finding in failures:
        loc = finding["path"]
        if finding.get("line") is not None:
            loc = f"{loc}:{finding['line']}"
        print(f"{loc}: {finding['level']} {finding['code']} {finding['message']}", file=sys.stderr)

    ignored = sum(
        1
        for f in report.get("findings", [])
        if f.get("level") == "warning" and f.get("code") in ALLOWED_WARNINGS
    )
    version = report.get("okf_version") or "unset"
    checked = report.get("files_checked", 0)
    print(
        f"OKF {version}: {checked} files checked, {len(failures)} failures, "
        f"{ignored} non-concept files skipped (W120)."
    )
    return 1 if failures else 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, default=Path("docs"), help="OKF bundle directory")
    parser.add_argument("--validator", type=Path, help="Path to an already checked-out validate.py")
    args = parser.parse_args()

    if args.validator:
        return run_validator(args.validator, args.bundle)
    with tempfile.TemporaryDirectory(prefix="okf-validator-") as tmp:
        validator = fetch_validator(Path(tmp))
        return run_validator(validator, args.bundle)


if __name__ == "__main__":
    raise SystemExit(main())
