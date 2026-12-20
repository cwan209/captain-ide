"""Which workspace crates a PR can affect, for CI's `rust` job (ci.yml).

Reads the PR's changed paths (repo-relative, one per line) on stdin and prints either `all` or the
`-p <crate>` arguments for every crate that changed plus every crate that depends on one of them,
directly or not (normal, dev and build dependencies alike). It is conservative: anything it cannot
place inside one crate's directory means `all`.

- A file under rust/ but outside rust/crates/<member>/ (Cargo.toml, Cargo.lock, the toolchain,
  clippy/rustfmt/deny config, scripts, the file-size allowlist) can change every crate: `all`.
- A file outside rust/, other than docs/ and design/, can be read by Rust code or tests (the
  protocol snapshot, install.sh, layout.ts): `all`.
- A crate whose sources name another crate's directory in a relative path (include_str! of
  ../../../captain-cli/cli-meta.json) counts as depending on that crate.
- Nothing under rust/crates/: `all` as well, since the job is cheap to run whole and this way a
  surprise never means "tested nothing".

Usage: python3 .github/scripts/rust-scope.py < changed-files   (run from the repo root)
"""

import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path.cwd()
CRATE_DIR_IN_PATH = re.compile(r"\.\./[^\"']*?(captain-[a-z0-9-]+)/")


def workspace():
    out = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        cwd=ROOT / "rust",
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    meta = json.loads(out)
    members = {}
    for pkg in meta["packages"]:
        crate_dir = Path(pkg["manifest_path"]).parent.resolve()
        members[pkg["name"]] = {
            "dir": crate_dir,
            "deps": {d["name"] for d in pkg["dependencies"] if d.get("path")},
        }
    by_dir = {m["dir"].name: name for name, m in members.items()}
    for name, m in members.items():
        for source in m["dir"].rglob("*.rs"):
            if "target" in source.parts:
                continue
            for dir_name in CRATE_DIR_IN_PATH.findall(source.read_text(errors="replace")):
                other = by_dir.get(dir_name)
                if other and other != name:
                    m["deps"].add(other)
    return members


def scope(paths, members):
    changed = set()
    crates_root = (ROOT / "rust" / "crates").resolve()
    dir_to_name = {m["dir"]: name for name, m in members.items()}
    for raw in paths:
        path = raw.strip()
        if not path:
            continue
        if path.startswith(("docs/", "design/")):
            continue
        if not path.startswith("rust/"):
            return None
        full = (ROOT / path).resolve()
        if crates_root not in full.parents:
            return None
        crate_dir = crates_root / full.relative_to(crates_root).parts[0]
        name = dir_to_name.get(crate_dir)
        if name is None:
            return None
        changed.add(name)
    if not changed:
        return None
    affected = set(changed)
    grew = True
    while grew:
        grew = False
        for name, m in members.items():
            if name not in affected and m["deps"] & affected:
                affected.add(name)
                grew = True
    return sorted(affected)


def main():
    paths = sys.stdin.read().splitlines()
    members = workspace()
    result = scope(paths, members)
    if result is None or len(result) == len(members):
        print("all")
    else:
        print(" ".join(f"-p {name}" for name in result))


if __name__ == "__main__":
    main()
