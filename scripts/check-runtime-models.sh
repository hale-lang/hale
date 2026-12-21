#!/usr/bin/env bash
# Build a self-contained Lean source package without invoking Hale.
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:?supply a fresh output directory}
mkdir -p "$(dirname "$out")"
mkdir "$out"
cp lean/HaleCore/lean-toolchain "$out/"
for name in Spans Arena Growth Pool ArenaReader SharedArena Histories Session; do
    cat "lean/Verification/$name.lean"
    echo
done > "$out/Runtime.lean"
cp tests/lean/verification/{arena,session}.lean "$out/"
cd "$out"
export LEAN_PATH="$PWD"
lean -DwarningAsError=true -o Runtime.olean Runtime.lean
lean -DwarningAsError=true arena.lean
lean -DwarningAsError=true session.lean
