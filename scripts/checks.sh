#!/bin/sh
# The three workspace checks, once per git tree. A tree that already passed in this worktree is
# not checked again: the implementer, the reviewer and the merge all call this script, and only
# the first call on a given tree pays for the build. CHECKS_FORCE=1 runs them anyway.
set -eu

root=$(git rev-parse --show-toplevel)
cd "$root"

tree=$(git rev-parse 'HEAD^{tree}')
stamp="$root/target/checks/$tree"
clean=$(git status --porcelain)

if [ -z "$clean" ] && [ -z "${CHECKS_FORCE:-}" ] && [ -f "$stamp" ]; then
    echo "checks: a árvore $tree já passou ($(cat "$stamp")); nada a rodar."
    exit 0
fi

cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace

# Only a clean tree, unchanged during the run, gets the pass.
if [ -z "$clean" ] && [ "$(git rev-parse 'HEAD^{tree}')" = "$tree" ] \
    && [ -z "$(git status --porcelain)" ]; then
    mkdir -p "$(dirname "$stamp")"
    date '+%Y-%m-%d %H:%M' > "$stamp"
    echo "checks: a árvore $tree passou."
else
    echo "checks: passaram, mas a árvore tinha mudanças fora de commit; nada foi registrado."
fi
