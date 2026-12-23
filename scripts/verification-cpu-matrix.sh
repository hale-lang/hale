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
# Eight fixtures are not expected to pass on any CPU. logging.hl needs
# its adapter. obligations.hl and diagnostics.hl are negative fixtures,
# and diagnostics.hl does not build. The other five carry claims that
# have no linked proof yet: settings.hl a method reached through a
# seam, expression.hl a structural refinement over a recursive type,
# lists.hl state in a bounded collection, and methods.hl and watch.hl
# claims about a method's result and about a watched subject.
set -u
hale=$(realpath "$1"); out=$2; shift 2
cpus=${*:-native x86-64 x86-64-v3 portable skylake-avx512 znver3 znver4}
fixtures=$(realpath tests/lean/verification)
mkdir -p "$out"; out=$(realpath "$out")

one() {
  src=$1; cpu=$2; dir=$out/$src-$cpu
  mkdir -p "$dir"; cd "$dir" || return
  cp "$fixtures/$src.hl" main.hl
  flag=(); [ "$cpu" != native ] && flag=(--target-cpu "$cpu")
  if ! "$hale" build main.hl "${flag[@]}" -o app >build.log 2>&1; then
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
