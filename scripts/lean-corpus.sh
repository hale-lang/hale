#!/usr/bin/env bash
# Emit and check the generated Lean package of every program in the
# corpus that declares a claim (spec/verification.md § Claims as
# theorems, F.69): the nightly `lean-corpus` job's one step, and a
# command to run by hand.
#
#   scripts/lean-corpus.sh [--out <dir>] [--hale <path>] [--no-lake]
#
# For each program: `hale verify <program> --lean <dir>` writes its
# package, and `hale verify <program> --check-lean <dir>` runs `lake
# build` on it. A certified claim Lean refuses is a soundness bug in
# the judgment or the projection; this script fails on it, prints the
# refusal (the claim's source line and the certificate's ordinal, as
# `--check-lean` reports them), and keeps going so one run names every
# such claim. A certificate the kernel ran out of budget on is neither a
# refusal nor a proof (`--check-lean` says so at the claim); it is counted
# and printed as `exhausted`, and fails the run only under
# LEAN_CORPUS_STRICT=1, because the remedy is a smaller certificate (a
# model slice), not a louder nightly. A program whose law a `verify` of
# its own refuses is reported and skipped: this is the Lean gate, not the
# claim gate.
#
# The programs: the example fixtures and the Hale-language tests that
# declare a `claims { }` block, the `--lean` pilots, DNA's law fixtures
# that pass, and the DNA trees `hale verify` holds clean. Every emission
# and build time is printed; the run is meant to fit a twenty-minute
# budget, and a program that outgrows it belongs in a slice of its own.
#
# F.69 (LN5): every package is emitted with `--lean-derive
# --lean-derive-budget none`, so the kernel also re-derives the model's
# relations from the program's lower rows (`derivation_checked`); a
# relation the compiler stated that its own lower rows do not derive to
# is a soundness bug, reported and counted as a refusal. The derivation
# sorts every edge in the kernel, which is why a build does not pay for
# it and this nightly does. LEAN_CORPUS_DERIVE=0 turns it off.
set -u

out="${LEAN_CORPUS_OUT:-}"
hale="${HALE:-}"
lake=1
derive=("--lean-derive" "--lean-derive-budget" "none")
if [ "${LEAN_CORPUS_DERIVE:-1}" = 0 ]; then
  derive=()
fi
while [ $# -gt 0 ]; do
  case "$1" in
    --out) out="$2"; shift 2 ;;
    --hale) hale="$2"; shift 2 ;;
    --no-lake) lake=0; shift ;;
    *) echo "lean-corpus.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
if [ -z "$hale" ]; then
  for c in target/release/hale "$(command -v hale 2>/dev/null)"; do
    if [ -n "$c" ] && [ -x "$c" ]; then hale="$c"; break; fi
  done
fi
if [ -z "$hale" ] || [ ! -x "$hale" ]; then
  echo "lean-corpus.sh: no hale binary (build the workspace, or pass --hale)" >&2
  exit 2
fi
if ! "$hale" --version >/dev/null 2>&1; then
  echo "lean-corpus.sh: $hale does not run (\`$hale --version\` failed)" >&2
  exit 2
fi
if [ -z "$out" ]; then
  out="$(mktemp -d "${TMPDIR:-/tmp}/hale-lean-corpus.XXXXXX")"
fi
mkdir -p "$out"

programs=()
# Example fixtures and Hale-language tests with a claims block, one file each.
while IFS= read -r f; do programs+=("$f"); done < <(grep -l 'claims {' crates/hale-codegen/tests/fixtures/examples/*.hl tests/hale/*.hl 2>/dev/null | sort)
# The pilots of `--lean`.
programs+=(tests/lean/pilot/pilot.hl tests/lean/pilot/families.hl tests/lean/pilot/wide.hl tests/lean/pilot/shop/shop.hl tests/lean/pilot/annotations.hl tests/lean/pilot/sets.hl tests/lean/pilot/listens.hl tests/lean/pilot/builds.hl tests/lean/pilot/flows.hl tests/lean/pilot/protocol.hl tests/lean/pilot/progress.hl)
# DNA's law fixtures that are meant to pass.
while IFS= read -r f; do programs+=("$f"); done < <(ls dna/tests/law/*_pass/main.hl 2>/dev/null | sort)
# The DNA trees `hale verify` holds clean (dna/core carries a deferred
# advisory the verify gate refuses, so its package is not emitted here).
programs+=(dna/host dna/operations dna/api)

emitted=0; checked=0; skipped=0; refused=0; exhausted=0; failed=0
started_all=$(date +%s)
for p in "${programs[@]}"; do
  name=$(echo "$p" | tr '/' '_' | sed 's/\.hl$//')
  dir="$out/$name"
  rm -rf "$dir"
  t0=$(date +%s)
  if ! log=$("$hale" verify "$p" --lean "$dir" "${derive[@]}" 2>&1); then
    if echo "$log" | grep -q 'wrote the Lean package'; then
      : # the law refused a claim, but the package of the certified rows was written
    elif echo "$log" | grep -qE '^(verify|check): |refusing to emit a Lean package|type error|parse error|error\[|^[^ ]+\.hl:[0-9]+:[0-9]+: '; then
      # The compiler ran and refused the program: a source the gate does
      # not judge, reported and skipped.
      skipped=$((skipped + 1))
      echo "skip  $p: verify did not emit a package: $(echo "$log" | grep -vE '^\s*$' | tail -1 | cut -c1-160)"
      continue
    else
      # No verdict and no package: the compiler invocation itself failed
      # (a missing binary, a crash, a bad flag). Never a skip.
      failed=$((failed + 1))
      echo "FAIL  $p: hale verify produced no verdict and no package:"
      echo "$log" | grep -vE '^\s*$' | sed 's/^/      /' | head -8
      continue
    fi
  fi
  theorems=$(echo "$log" | sed -n 's/.*: \([0-9]*\) theorem(s), \([0-9]*\) law row(s) not emitted.*/\1 theorems, \2 not emitted/p' | tail -1)
  if echo "$log" | grep -q 'derivation stated over'; then
    theorems="$theorems, $(echo "$log" | sed -n 's/^derivation stated over \([0-9]*\) rows.*/derivation over \1 rows/p' | tail -1)"
  fi
  if echo "$log" | grep -q 'mismatch(es) the kernel will refuse'; then
    echo "      $p: the compiler's own comparison names mismatches the kernel will refuse:"
    echo "$log" | grep -E '^  (edges|fnPublishes|subscribersAt|locusSubjects|routes):' | sed 's/^/        /' | head -12
  fi
  emitted=$((emitted + 1))
  t1=$(date +%s)
  if [ "$lake" = 0 ]; then
    echo "emit  $p: $theorems ($((t1 - t0)) s)"
    continue
  fi
  if clog=$("$hale" verify "$p" --check-lean "$dir" 2>&1); then
    checked=$((checked + 1))
    echo "ok    $p: $theorems; Lean checked in $(( $(date +%s) - t1 )) s"
  else
    code=$?
    if echo "$clog" | grep -q 'derivation: the compiler stated relations'; then
      refused=$((refused + 1))
      echo "REFUSED $p: the model's relations are not what the lower rows derive to — a soundness bug in the derivation or the projection:"
    elif echo "$clog" | grep -q 'soundness bug'; then
      refused=$((refused + 1))
      echo "REFUSED $p: the compiler certified a claim Lean refused — a soundness bug:"
    elif echo "$clog" | grep -q 'ran out of a resource'; then
      exhausted=$((exhausted + 1))
      echo "EXHAUSTED $p: a certificate exceeded the kernel's evaluation budget — not a refusal and not a proof:"
    else
      failed=$((failed + 1))
      echo "FAIL  $p: --check-lean exited $code:"
    fi
    echo "$clog" | grep -vE '^\s*$|did not build: build failed' | sed 's/^/      /' | head -20
  fi
done
echo "lean-corpus: $emitted emitted, $checked checked, $skipped skipped, $refused refused, $exhausted exhausted, $failed failed, in $(( $(date +%s) - started_all )) s (packages under $out)"
if [ "$refused" -gt 0 ] || [ "$failed" -gt 0 ]; then
  exit 1
fi
if [ "$lake" = 1 ] && [ "$checked" -eq 0 ]; then
  echo "lean-corpus: nothing was checked; a run that proves nothing is not a passing run" >&2
  exit 1
fi
if [ "$exhausted" -gt 0 ] && [ "${LEAN_CORPUS_STRICT:-0}" = 1 ]; then
  exit 1
fi
