#!/usr/bin/env bash
# Exercise the real path classifier and Actions event router on temporary
# commits. No network, runner variables or repository state required.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
cd "$tmp"
git init -q .
git config user.email t@t
git config user.name t
git config commit.gpgsign false
mkdir -p docs dna lean
echo a > README.md
echo a > docs/a.md
echo a > dna/a.hl
echo a > lean/test.lean
git add -A && git commit -qm base
base=$(git rev-parse HEAD)
git update-ref refs/remotes/origin/main "$base"

# Assert the complete list, including build dependencies and exclusions.
expect() {
  local name=$1 profile=$2 actual=$3 checks='scope fragments' want
  if [[ $profile != assets ]]; then checks+=' quick-build quick'; fi
  case "$profile" in
    assets) ;;
    docs) checks+=' docs' ;;
    face) checks+=' docs face-api face-browser' ;;
    dna) checks+=' build-cli cli face-api face-browser dna' ;;
    verification) checks+=' build-cli cli lean corpus' ;;
    compiler) checks+=' build-cli cli lean corpus face-api face-browser dna build-codegen codegen tsan asan' ;;
    full) checks+=' docs build-cli cli lean corpus face-api face-browser dna build-codegen codegen tsan asan cross parity genmc' ;;
    *) exit 1 ;;
  esac
  if [[ ${4:-} == scoped-integration && $profile != full ]]; then
    checks=${checks/ lean corpus/ lean}
  fi
  want=$(jq -cn --arg list "$checks" '$list | split(" ")')
  if ! grep -Fxq "profile=$profile" <<< "$actual" || ! grep -Fxq "jobs=$want" <<< "$actual"; then
    echo "FAIL $name: wanted $profile $want, got $actual" >&2
    exit 1
  fi
  echo "ok $name ($profile)"
}

change() {
  local name=$1 file
  shift
  git checkout -q -B "test-$name" "$base"
  for file in "$@"; do
    mkdir -p "$(dirname "$file")"
    echo "$name" >> "$file"
  done
  git add -A && git commit -qm "$name"
}

# The shadow Lean decision, beside the plan it never changes.
shadow() {
  local name=$1 want=$2 actual=$3
  if ! grep -Fxq "lean_shadow=$want" <<< "$actual"; then
    echo "FAIL $name: wanted lean_shadow=$want, got $(grep lean_shadow <<< "$actual")" >&2
    exit 1
  fi
}

case_() {
  local name=$1 profile=$2
  shift 2
  change "$name" "$@"
  expect "$name" "$profile" "$(bash "$here/ci-scope.sh" "$base" HEAD)"
}

# A case with its shadow decision.
case_shadow() {
  local name=$1 profile=$2 want=$3 out
  shift 3
  change "$name" "$@"
  out=$(bash "$here/ci-scope.sh" "$base" HEAD)
  expect "$name" "$profile" "$out"
  shadow "$name" "$want" "$out"
}

case_ readme assets README.md assets/readme/banner.png
case_shadow docs docs n/a docs/a.md spec/verification.md unreleased/1.md assets/banner.svg
case_shadow lean verification run lean/HaleCore/HaleCore/Check.lean tests/lean/pilot/pilot.hl
case_ verify verification crates/hale-cli/src/verbs/check/lean/artifact/entry.rs docs/a.md
case_shadow renderer verification run crates/hale-lean/src/interval.rs
case_shadow mixed-renderer compiler run crates/hale-lean/src/lib.rs crates/hale-cli/src/verbs/build.rs
# A manifest change can alter the dependency graph. Keep full CI for it.
case_ renderer-manifest full crates/hale-lean/Cargo.toml
case_ ingestion verification crates/hale-cli/src/verbs/ingest_lean.rs scripts/extract-lean-kernel.py
case_ cli-verify verification crates/hale-cli/tests/lean_verify/verification/handlers.rs
case_shadow verify-mixed compiler run lean/test.lean crates/hale-types/src/check.rs
case_shadow model compiler run crates/hale-model/src/proof.rs
case_shadow cli compiler skip crates/hale-cli/src/verbs/build.rs
case_shadow proof-engine compiler run crates/hale-types/src/proof.rs
case_shadow lsp compiler skip crates/hale-lsp/src/lib.rs
case_shadow stdlib compiler run crates/hale-stdlib/hl/s.hl
case_shadow cli-tests compiler skip crates/hale-cli/tests/fixtures/ts-client/run.mjs
# L-8a: a verification input in a mixed diff keeps Lean; the proof engine's
# modules are producers, not only proof.rs.
case_shadow mixed-lean-source compiler run crates/hale-cli/tests/fixtures/ts-client/run.mjs lean/Verification/StructuralState.lean
case_shadow mixed-lean-test compiler run crates/hale-cli/tests/fixtures/ts-client/run.mjs crates/hale-cli/tests/lean_verify/verification/native_prior.rs
case_shadow proof-module compiler run crates/hale-types/src/proof/structural/reduce/spine/framed.rs
case_shadow proof-closure compiler run crates/hale-types/src/proof/closure/plan.rs
case_shadow dna dna n/a dna/a.hl iris/example.hl dna/face/web/app.js
case_ api dna tests/api-contract/program.hl crates/hale-cli/src/api_gen/ts_client.rs
case_ face face dna/face/tests/tasks.spec.mjs dna/face/package-lock.json
case_ mixed full dna/a.hl lean/test.lean
case_ workflow full .github/workflows/tests.yml
case_ script full scripts/other.sh
case_ manifest full Cargo.lock
case_shadow runtime full run crates/hale-codegen/runtime/lotus.c
case_ codegen full crates/hale-codegen/tests/test.rs
case_ models full verification/example.c
case_ unknown full another/new.file
case_ newline full $'lean/path\nfile'
case_ rename-source assets README.md
git mv dna/a.hl lean/moved.hl
git commit -qm rename
expect rename full "$(bash "$here/ci-scope.sh" "$base" HEAD)"
expect bad-base full "$(bash "$here/ci-scope.sh" invalid HEAD)"
expect empty full "$(bash "$here/ci-scope.sh" "$base" "$base")"

export GITHUB_REF=refs/heads/main GITHUB_EVENT_PATH="$tmp/.git/event.json"
event() {
  local name=$1 kind=$2 body=$3 profile=$4 matrix=$5 proofs=$6 got
  echo "$body" > "$GITHUB_EVENT_PATH"
  got=$(GITHUB_EVENT_NAME="$kind" bash "$here/ci-scope.sh" --event)
  if [[ $kind == push || $kind == merge_group ]]; then
    expect "$name" "$profile" "$got" scoped-integration
  else
    expect "$name" "$profile" "$got"
  fi
  grep -Fxq "matrix=$matrix" <<< "$got"
  grep -Fxq "proofs=$proofs" <<< "$got"
  grep -q '^lean_shadow=\(run\|skip\|n/a\)$' <<< "$got"
}

change verification lean/test.lean
event pr pull_request "{\"pull_request\":{\"base\":{\"ref\":\"main\",\"sha\":\"$base\"}}}" verification false false
event push push "{\"before\":\"$base\"}" verification false true
event main-group merge_group "{\"merge_group\":{\"base_ref\":\"refs/heads/main\",\"base_sha\":\"$base\"}}" verification false false
event bad-push push '{"before":"0000000000000000000000000000000000000000"}' full true true 2>/dev/null
change dna-push dna/a.hl
event dna-push push "{\"before\":\"$base\"}" dna true false
change full verification/sample.c
event full-push push "{\"before\":\"$base\"}" full true true
# Last PR is README-only, but the speculative parent contains compiler work.
change parent crates/hale-model/src/proof.rs
parent=$(git rev-parse HEAD)
echo b >> README.md && git commit -qam child
event stacked merge_group "{\"merge_group\":{\"base_ref\":\"refs/heads/main\",\"base_sha\":\"$parent\"}}" compiler false false
change art README.md
event art-push push "{\"before\":\"$base\"}" assets false false
event nightly schedule '{}' full true true
event manual workflow_dispatch '{}' full true true
event release-group merge_group '{"merge_group":{"base_ref":"refs/heads/releases"}}' full true true
event promotion pull_request '{"repository":{"full_name":"org/repo"},"pull_request":{"base":{"ref":"releases"},"head":{"ref":"main","repo":{"full_name":"org/repo"}}}}' full true true
for source in 'org/repo feature' 'fork/repo main'; do
  jq -n --arg repo "${source% *}" --arg ref "${source#* }" \
    '{repository:{full_name:"org/repo"},pull_request:{base:{ref:"releases"},head:{ref:$ref,repo:{full_name:$repo}}}}' > "$GITHUB_EVENT_PATH"
  if GITHUB_EVENT_NAME=pull_request bash "$here/ci-scope.sh" --event 2>/dev/null; then
    echo "FAIL accepted promotion from $source" >&2
    exit 1
  fi
  echo "ok rejected promotion from $source"
done
