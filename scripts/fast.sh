#!/bin/sh
# The agent's gate after every step: what changed against BASE (default main)
# and what depends on it. `make ci` is the full gate, run before a merge.
#
# usage: scripts/fast.sh        (or: make fast [BASE=ref])
#
# The plugins and tools are built first, then the steps run cheapest first:
#   - fmt, the dogfood check and the generated docs;
#   - `rule test` of the rules whose files changed, or of all of them
#     when something that judges every rule changed; a skipped example fails;
#   - the Go, TypeScript and Python checks only when that plugin changed;
#   - clippy and `cargo test` of the changed crates and their dependents.
# scripts/changed.py states what each change selects.
set -efu

root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
lighthouse=target/release/lighthouse

step() {
    printf '== %s\n' "$*"
    started=$(date +%s)
    "$@"
    printf '   %s s\n' "$(($(date +%s) - started))"
}

eval "$(python3 scripts/changed.py "${BASE:-main}")"
printf 'changed: crates=[%s] go=%s typescript=%s python=%s rules=[%s] all_rules=%s\n' \
    "$crates" "$go" "$typescript" "$python" "$rules" "$all_rules"

step make -s plugins cli tools
step cargo fmt --all --check
step "$lighthouse" check . --allow-incomplete
step "$lighthouse" docs check --reference
if [ -n "$all_rules" ]; then
    step make -s examples
elif [ -n "$rules" ]; then
    step make -s examples RULES="$rules"
fi
if [ -n "$go" ]; then
    step sh -c 'cd plugins/lang-go && test -z "$(gofmt -l .)" && go vet ./... && go test ./... && cd sdk && go run ./gen -check'
fi
if [ -n "$typescript" ]; then
    step sh -c 'cd plugins/lang-typescript && npm test'
fi
if [ -n "$python" ]; then
    step sh -c 'cd plugins/lang-python && ruff format --check . && ruff check . && python3 -I scripts/wire.py --check && python3 -I -m unittest discover -s tests -t .'
fi
if [ -n "$crates" ]; then
    packages=""
    for crate in $crates; do packages="$packages -p $crate"; done
    # shellcheck disable=SC2086
    step cargo clippy $packages --all-targets -- -D warnings
    # shellcheck disable=SC2086
    step cargo test $packages
fi
echo "fast gate passed"
