"""Test the local VM against a sibling ml2drender without editing its lockfile."""

import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("renderer", type=Path)
    renderer = parser.parse_args().renderer.resolve()
    vm = Path(__file__).resolve().parents[1]
    if not (renderer / "crates/core/Cargo.toml").is_file():
        parser.error(f"expected an ml2drender workspace at {renderer}")

    # Keep the cache across runs. Only the workspace root and lockfile are disposable.
    target = Path(os.environ.get("CARGO_TARGET_DIR", vm / "target/downstream")).resolve()
    with tempfile.TemporaryDirectory(prefix="ml-style-downstream-") as tmp:
        root = Path(tmp)
        for name in ("Cargo.toml", "Cargo.lock"):
            shutil.copyfile(renderer / name, root / name)
        for name in ("crates", "fixtures"):
            (root / name).symlink_to(renderer / name, target_is_directory=True)

        # Launch in the renderer checkout to inherit its Cargo configuration.
        args = [
            "--manifest-path", str(root / "Cargo.toml"),
            "-p", "ml2drender",
            "--config", f"patch.crates-io.ml-style-vm.path={json.dumps(str(vm), ensure_ascii=False)}",
        ]
        tree = subprocess.check_output(
            ["cargo", "tree", *args, "--color", "never", "--depth", "1", "--prefix", "none"],
            cwd=renderer, text=True,
        )
        # An incompatible version can make Cargo silently use the registry version.
        if not any(line.startswith("ml-style-vm ") and line.endswith(f"({vm})") for line in tree.splitlines()):
            raise SystemExit(f"ml2drender did not select the local VM at {vm}. Check its version requirement.")
        print(f"Testing {vm} in {renderer} with target directory {target}", flush=True)
        subprocess.run(
            ["cargo", "test", *args, "--locked", "--lib", "--target-dir", str(target)],
            cwd=renderer, check=True,
        )


if __name__ == "__main__":
    try:
        main()
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode) from error
