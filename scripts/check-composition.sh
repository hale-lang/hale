#!/usr/bin/env bash
# Exercise the checked join with the original row modules of a trusted
# --lean package. With no arguments check the committed pilot packages.
# Usage: scripts/check-composition.sh [<package> <exclusion ordinal> ...]
set -euo pipefail
root="$(cd "$(dirname "$0")/.." && pwd)"
if (( $# == 0 )); then
  set -- "$root/tests/lean/pilot/pilot.lean" 2 \
         "$root/tests/lean/pilot/sets.lean" 0 \
         "$root/tests/lean/pilot/families.lean" 4 \
         "$root/tests/lean/pilot/families.lean" 5
fi
if (( $# % 2 )); then
  echo 'expected one package and ordinal per check' >&2
  exit 2
fi
core="$root/lean/HaleCore"
(cd "$core" && lake build Language.SubstitutionChecks)
scratch="$(mktemp -d "${TMPDIR:-/tmp}/hale-composition.XXXXXXXX")"
trap 'rm -rf "$scratch"' EXIT
while (( $# )); do
  package="$1"
  n="$2"
  shift 2
  if [[ ! "$n" =~ ^[0-9]+$ ]]; then
    echo "invalid claim ordinal $n" >&2
    exit 2
  fi
  work="$(mktemp -d "$scratch/run.XXXXXXXX")"
  cp "$package"/{Model,Claims,Certs}.lean "$work/"
  cat >"$work"/Probe.lean <<EOF
import Language.Substitution
import Model
import Claims
import Certs
open HaleCore HaleCore.Composition

def part : Part := { model := model_$n, claim := claim_$n, cert := cert_$n }
#guard match compose? [part] part.model part.claim with
  | some k => check part.claim part.model k
  | none => false
#guard (compose? [{part with cert := .none}] part.model part.claim).isNone
EOF
  (
    cd "$core"
    lake env bash -eu -c '
      cd "$1"
      export LEAN_PATH="$PWD:$LEAN_PATH"
      for module in Model Claims Certs; do
        lean -o "$module.olean" "$module.lean"
      done
      lean Probe.lean
    ' probe "$work"
  )
  echo "composition accepted $package claim $n and rejected a missing certificate"
done
