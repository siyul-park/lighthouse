#!/usr/bin/env python3
"""What changed against a base ref, as shell assignments for scripts/fast.sh.

usage: scripts/changed.py [base-ref]   (default: main)

The files changed since the merge base (committed, staged, unstaged and
untracked) select by where they lie, as `cargo metadata` places them. Prints:
  crates=<names>   crates to test and lint: a crate's test selects the crate;
                   another of its files also every crate that depends on it
                   and the direct dev-dependents of those; a file of no crate,
                   a plugin's file or a fixture under `tests/` selects all,
                   since the tests read or start them and nothing states which
  go=1 typescript=1 python=1   the checks of that language plugin
"""

import json
import os
import re
import subprocess
import sys

# The `.rs` files that are tests; anything else under `tests/` is data.
TEST = re.compile(r"/(tests/(it/.*|[^/]*)|src/(.*/)?tests(/.*)?)\.rs$")
# What the checks of a language plugin read: its directory and the wire; the
# tests of the Go provider also index the conformance cases.
CHECKS = {
    "go": (
        "plugins/lang-go/",
        "protocol/",
        "crates/lighthouse-rpc/tests/conformance/go/",
    ),
    "typescript": ("plugins/lang-typescript/", "protocol/"),
    "python": ("plugins/lang-python/", "protocol/"),
}


def git(*args: str) -> str:
    """Runs git and returns its output."""
    return subprocess.run(
        ["git", *args], capture_output=True, text=True, check=True
    ).stdout


def changed_files(base: str) -> set[str]:
    """The files changed since the merge base with `base`, untracked ones too."""
    since = git("merge-base", "HEAD", base).strip()
    return set(git("diff", "--name-only", "--no-renames", since).split()) | set(
        git("ls-files", "--others", "--exclude-standard").split()
    )


def unread(path: str) -> bool:
    """Whether surely nothing reads `path`."""
    if "/rules/" in path or "/tests/" in path:
        return False
    return (
        path.startswith(".github/")
        or path in (".coderabbit.yaml", "renovate.json")
        or os.path.basename(path) == "README.md"
        or ("/" not in path and path.endswith(".md"))
    )


def workspace() -> tuple[dict, dict, dict]:
    """The directory of each workspace package by name, and who depends on
    each: `normal` and `dev` dependencies apart."""
    done = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--offline", "--no-deps"],
        capture_output=True,
        text=True,
        check=True,
    )
    meta = json.loads(done.stdout)
    root = meta["workspace_root"] + "/"
    dirs = {
        p["name"]: os.path.dirname(p["manifest_path"]).removeprefix(root) + "/"
        for p in meta["packages"]
    }
    normal, dev = ({name: set() for name in dirs} for _ in range(2))
    for package in meta["packages"]:
        for dep in package["dependencies"]:
            if dep["name"] in dirs:
                users = dev if dep["kind"] == "dev" else normal
                users[dep["name"]].add(package["name"])
    return dirs, normal, dev


def affected_crates(files: set[str]) -> list[str]:
    """The crates a change of `files` can break."""
    dirs, normal, dev = workspace()
    tests, built = set(), set()
    for path in files:
        if unread(path):
            continue
        name = next((n for n, d in dirs.items() if path.startswith(d)), None)
        if name and TEST.search(path):
            tests.add(name)
        elif (
            not name
            or dirs[name].startswith("plugins/")
            or path.startswith(dirs[name] + "tests/")
        ):
            return sorted(dirs)
        else:
            built.add(name)
    todo = list(built)
    while todo:
        for user in normal[todo.pop()] - built:
            built.add(user)
            todo.append(user)
    return sorted(tests | built | {user for name in built for user in dev[name]})


def main() -> None:
    """Prints what changed."""
    files = changed_files(sys.argv[1] if len(sys.argv) > 1 else "main")
    out = {"crates": " ".join(affected_crates(files))}
    for language, read in CHECKS.items():
        out[language] = "1" if any(f.startswith(read) for f in files) else ""
    for key, value in out.items():
        print(f"{key}='{value}'")


if __name__ == "__main__":
    main()
