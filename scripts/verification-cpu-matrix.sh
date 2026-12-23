#!/usr/bin/env bash
# Check every native verification fixture's linked proof across target CPUs.
#
#   scripts/verification-cpu-matrix.sh HALE OUTDIR [cpu ...]
#
# Run from the repository root with a compiler built from this tree and
# Lake on PATH. Prints one line per fixture and CPU: `ok`, `FAIL` with
# the first refused theorem, or `BUILD-FAIL`. `native` means a build
# tuned for this host. A per-artifact proof depends on the instructions
# the compiler selected, so a CPU that passes here is one whose builds
# the decoders accept, and nothing more.
#
# Nine fixtures are not expected to pass on any CPU. logging.hl needs
# its adapter. obligations.hl is a negative fixture, and diagnostics.hl
# carries a claim the model does not certify, for the diagnostics
# tests, so it does not build. expression.hl and lists.hl carry claims
# that have no linked proof yet: a structural refinement over a
# recursive type, and state in a bounded collection. lengths.hl and
# rays.hl fail at their first linked entry, `refine_0`. methods.hl and
# watch.hl have no claim the linked check binds, so there is no
# artifact proof to make.
set -u
hale=$(realpath "$1"); out=$2; shift 2
cpus=${*:-native x86-64 x86-64-v3 portable skylake-avx512 znver3 znver4}
fixtures=$(realpath tests/lean/verification)
mkdir -p "$out"; out=$(realpath "$out")

one() {
  src=$1; cpu=$2; dir=$out/$src-$cpu
  mkdir -p "$dir"; cd "$dir" || return
  cp "$fixtures/$src.hl" main.hl || return
  # Stage sibling modules and seed directories for transitive imports.
  # Keep the selected entry at main.hl, as in verification-coverage.py.
  for seed in "$fixtures"/*; do
    if [[ -d "$seed" ]] && compgen -G "$seed/*.hl" >/dev/null; then
      cp -R "$seed" . || return
    elif [[ -f "$seed" && "$seed" == *.hl &&
            "$seed" != "$fixtures/$src.hl" && "$seed" != "$fixtures/main.hl" ]]; then
      cp "$seed" . || return
    fi
  done
  flag=(); [ "$cpu" != native ] && flag=(--target-cpu "$cpu")
  if ! "$hale" build --lean-derive main.hl "${flag[@]}" -o app >build.log 2>&1; then
    echo "$src $cpu BUILD-FAIL"; return
  fi
  if "$hale" verify main.hl --lean pkg --lean-derive --lean-artifact app \
      --check-lean pkg >verify.log 2>&1; then
    echo "$src $cpu ok"
  else
    echo "$src $cpu FAIL $(grep -m1 -o 'Artifact.lean:[0-9]*' verify.log)"
  fi
}
export -f one; export hale out fixtures

for f in "$fixtures"/*.hl; do
  s=$(basename "$f" .hl)
  [ "$s" = quote ] && continue
  for c in $cpus; do echo "$s $c"; done
done | xargs -P "${JOBS:-8}" -L1 bash -c 'one "$0" "$1"' | sort
