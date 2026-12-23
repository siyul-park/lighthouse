#!/usr/bin/env python3
"""What changed against a base ref, as shell assignments for scripts/fast.sh.

usage: scripts/changed.py [base-ref]   (default: main)

The files changed since the merge base (committed, staged, unstaged and
untracked) are mapped to what reads them. Nothing here lists crates or
plugins: `cargo metadata` states who depends on whom, the paths that sources
name outside their own directory (`../../docs/x.md`) state who reads what. A path
built from parts (`join("..").join("docs")`) is not seen. Prints:
  crates=<names>   crates to test and lint: those a file is built into with
                   every crate that depends on them, the dependents of their
                   tests (dev-dependencies, one level), those whose tests
                   read the file and, for a plugin, those that can start one
  go=1 typescript=1 python=1   the checks of that language plugin
  rules=<ids>      the rules whose files changed, or `pack/*`
  all_rules=1      something that judges every rule changed
"""

import glob
import json
import os
import re
import subprocess
import sys

# A change of one of these can change every crate.
WORKSPACE = {"Cargo.toml", "Cargo.lock", ".cargo/config.toml"}
# How the plugins are built and which tools the examples run.
TOOLCHAIN = ("Makefile", "scripts/tools/")
# The plugins, whose processes and rules the tests and the examples run.
PLUGINS = "plugins/"
# The wire, which every plugin and every example goes through.
WIRE = "protocol/"
LANGUAGES = ("go", "typescript", "python")
# A path that leaves the directory of the source or of its package.
OUTSIDE = re.compile(r'"(?:\$CARGO_MANIFEST_DIR/)?((?:\.\./)+[\w./-]*[\w-])')


def git(*args):
    """Runs git and returns its output."""
    return subprocess.run(
        ["git", *args], capture_output=True, text=True, check=True
    ).stdout


def changed_files(base):
    """The files changed since the merge base with `base`, untracked ones too."""
    since = git("merge-base", "HEAD", base).strip()
    return set(git("diff", "--name-only", "--no-renames", since).split()) | set(
        git("ls-files", "--others", "--exclude-standard").split()
    )


def workspace():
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


def is_test(path):
    """Whether only tests read `path`. Rules and their examples are product."""
    return "/rules/" not in path and (
        "/tests/" in path
        or "/test/" in path
        or path.endswith(("/tests.rs", "_test.go"))
    )


def sources(directory, suffix):
    """The source files under `directory`, but no build script: its paths are
    patterns, not names."""
    for folder, folders, files in os.walk(directory):
        folders[:] = [f for f in folders if f not in ("node_modules", "target")]
        for name in files:
            if name.endswith(suffix) and name != "build.rs":
                yield os.path.join(folder, name)


def outside(directory, suffix):
    """The paths outside `directory` that its sources name, each with the
    source that names it. A name is relative to the source (`include_str!`,
    Go) or to the package (`CARGO_MANIFEST_DIR`): both are taken where they
    exist."""
    for source in sources(directory, suffix):
        with open(source, encoding="utf-8") as f:
            for name in OUTSIDE.findall(f.read()):
                for base in (os.path.dirname(source), directory):
                    path = os.path.normpath(os.path.join(base, name))
                    if os.path.exists(path) and not path.startswith((directory, "..")):
                        yield path, source


def reads(path, file):
    """Whether a source that names `path` reads `file`. One that names the
    directory of the plugins reads their manifests and rules."""
    if path == "plugins":
        return file.startswith("plugins/") and (
            "/rules/" in file or file.endswith("lighthouse-plugin.toml")
        )
    return file == path or file.startswith(path + "/")


def closure(hit, users):
    """`hit` and every crate that depends on one of them through `users`."""
    seen, todo = set(hit), list(hit)
    while todo:
        for user in users[todo.pop()] - seen:
            seen.add(user)
            todo.append(user)
    return seen


def readers(files, dirs):
    """The crates that name one of `files` from outside: those it is built
    into, those whose tests alone read it, and the files so named."""
    built, tested, read = set(), set(), set()
    for name, directory in dirs.items():
        for path, source in outside(directory, ".rs"):
            hit = {f for f in files if reads(path, f)}
            read |= hit
            if hit:
                (tested if is_test(source) else built).add(name)
    return built, tested, read


def owners(files, dirs):
    """The crates `files` are built into, the crates whose tests alone read
    them, and `files` without the documents nothing reads."""
    built, tested, read = readers(files, dirs)
    # A document is read only where something names it, among the sources
    # (which embed their neighbours) or as an example.
    files = {
        f
        for f in files
        if not f.endswith(".md")
        or f in read
        or any(part in f for part in ("/src/", "/rules/", "/tests/"))
    }
    for name, directory in dirs.items():
        for f in files:
            if f.startswith(directory):
                (tested if is_test(f) else built).add(name)
    if files & WORKSPACE:
        built = set(dirs)
    return built, tested, files


def judges(files, dirs, normal):
    """Whether one of `files` can change what any rule example sees: it is the
    toolchain, the wire, a plugin, or built into the composition root."""
    root = {name for name in dirs if "lighthouse-session" in closure({name}, normal)}
    product = (PLUGINS, *TOOLCHAIN, WIRE, *(dirs[n] for n in root))
    return any(
        "/rules/" not in f
        and not is_test(f)
        and (f in WORKSPACE or f.startswith(product))
        for f in files
    )


def select(files):
    """The crates to test, and whether every rule example is to run."""
    dirs, normal, dev = workspace()
    built, tested, files = owners(files, dirs)
    run = closure(built, normal)
    tested |= {user for name in run for user in dev[name]}
    if any(dirs[name].startswith(PLUGINS) for name in run) or any(
        f.startswith(PLUGINS) and not is_test(f) for f in files
    ):
        # The tests that start a plugin do so through the test support.
        tested |= dev["lighthouse-test-support"]
    return sorted(run | tested), judges(files, dirs, normal)


def language_checks(language, files):
    """Whether the checks of the plugin written in `language` read a change:
    its own files, the wire, and what its Go sources name outside it."""
    directory = f"plugins/lang-{language}/"
    named = [path for path, _ in outside(directory, ".go")]
    return any(
        f.startswith((directory, WIRE)) or any(reads(path, f) for path in named)
        for f in files
    )


def documents(path):
    """The kind and name of each document of a resource file; a rule without a
    check, which has no examples to run, is no rule here."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    for document in re.split(r"^---\s*$", text, flags=re.M):
        kind = re.search(r"^kind:\s*(\w+)", document, re.M)
        name = re.search(r"^metadata:\n(?:[ ]+.*\n)*?[ ]+name:\s*(\S+)", document, re.M)
        if kind:
            unchecked = kind.group(1) == "Rule" and not re.search(
                r"^  check:", document, re.M
            )
            yield "Unchecked" if unchecked else kind.group(1), name and name.group(1)


def rules_in(path):
    """The ids `rule test` runs for a changed file of a pack: the rules it
    declares, or `pack/*` for anything else (the pack, an attribute, an
    example's source, a file that is gone). A pack without rules has none."""
    root, inside = path.split("/rules/", 1)
    pack = inside.split("/")[0]
    if path.endswith((".yaml", ".yml")) and os.path.exists(path):
        found = list(documents(path))
        if found and all(kind == "Rule" for kind, _ in found):
            return [name for _, name in found]
    has_rules = any(
        kind == "Rule"
        for source in glob.glob(f"{root}/rules/{pack}/**/*.yaml", recursive=True)
        for kind, _ in documents(source)
    )
    return [f"{pack}/*"] if has_rules else []


def main():
    """Prints what changed."""
    files = changed_files(sys.argv[1] if len(sys.argv) > 1 else "main")
    crates, all_rules = select(files)
    out = {"crates": " ".join(crates)}
    for language in LANGUAGES:
        out[language] = "1" if language_checks(language, files) else ""
    out["all_rules"] = "1" if all_rules else ""
    packed = [f for f in files if f.startswith("plugins/") and "/rules/" in f]
    out["rules"] = " ".join(sorted({i for f in packed for i in rules_in(f)}))
    for key, value in out.items():
        print(f"{key}='{value}'")


if __name__ == "__main__":
    main()
