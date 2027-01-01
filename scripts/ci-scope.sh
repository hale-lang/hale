#!/usr/bin/env bash
# Print the CI plan for <base> [head], or use --event on a checked-out
# Actions merge commit. The plan is also the required check's allowlist
# of jobs that must succeed. Never use a changed-file count from the API.
set -euo pipefail

# What one changed path is to the plan: art (never a check), prose (the
# docs profile), verification, face, dna, compiler, or full (runtime,
# codegen, foreign shims, CI, manifests, unknown). classify folds these into
# a profile; lean_shadow asks it which paths are verification inputs.
path_kind() {
  case "$1" in
    README.md|assets/*) echo art ;;
    docs/*|spec/*|notes/*|agents/*|unreleased/*.md|AGENTS.md|CLAUDE.md|CHANGELOG.md|CONTRIBUTING.md|STABILITY.md|LICENSE|NOTICE)
    echo prose ;;
    lean/*|tests/lean/*|crates/hale-lean/src/*|crates/hale-lean/tests/*|\
    crates/hale-cli/tests/lean_verify.rs|crates/hale-cli/tests/lean_verify/*|crates/hale-cli/tests/lean_differential.rs|\
    crates/hale-cli/src/verbs/check/lean.rs|crates/hale-cli/src/verbs/check/lean/*|\
    crates/hale-cli/src/verbs/ingest_lean.rs|crates/hale-cli/src/verbs/ingest_lean/*|\
    crates/hale-cli/src/verbs/lean_evidence.rs|crates/hale-cli/src/verbs/lean_evidence/*|\
    scripts/lean-corpus.sh|scripts/check-runtime-models.sh|scripts/verification-cpu-matrix.sh|\
    scripts/check-fixed-block.py|scripts/check-rounded-layer.py|scripts/check-stored-stream.py|\
    scripts/benchmark-lean-tower.py|scripts/check-lean-architecture.py|scripts/check-lean-structure.py|\
    scripts/check-lean-tower.py|scripts/extract-lean-kernel.py|scripts/lean-kernel-coverage.py|\
    scripts/test_lean_kernel_coverage.py|scripts/verification-coverage.py|scripts/test_verification_staging.py)
      echo verification ;;
    dna/face/web/*|dna/face/tests/*|dna/face/README.md|dna/face/package.json|dna/face/package-lock.json)
      echo face ;;
    dna/*|iris/*|tests/api-contract/*|tests/hale/api/client/*|\
    crates/hale-cli/src/api_gen/*|crates/hale-cli/tests/dna_*.rs)
      echo dna ;;
    # Shared compiler paths reach ordinary applications, even on proof PRs.
    crates/hale-cli/*|crates/hale-model/*|crates/hale-types/*|crates/hale-frontend/*|\
    crates/hale-syntax/*|crates/hale-graph/*|crates/hale-lsp/*|crates/hale-stdlib/*|\
    crates/hale-verify/*|crates/hale-corpus/*|crates/hale-dna/*|crates/hale-iris/*|tests/hale/*|play/*)
      echo compiler ;;
    # Runtime, codegen, foreign shims, CI, manifests and unknown paths.
    *) echo full ;;
  esac
}

# Profiles are additive only where both kinds of work are covered.
# In particular, prose accompanying a feature does not widen its scope.
classify() {
  local base=$1 head=$2 changed path profile=assets next
  if [[ -z $base || -z $head ]] ||
     ! git rev-parse --verify --quiet "$base^{commit}" >/dev/null ||
     ! git rev-parse --verify --quiet "$head^{commit}" >/dev/null ||
     ! changed=$(git -c core.quotePath=true diff --no-renames --name-only "$base...$head" --) ||
     [[ -z $changed ]]; then
    echo full
    return
  fi
  # Git quotes paths containing newlines. Such names fall through to full.
  while IFS= read -r path; do
    case "$(path_kind "$path")" in
      art) continue ;;
      prose)
        if [[ $profile == assets ]]; then profile=docs; fi
        continue ;;
      full) echo full; return ;;
      *) next=$(path_kind "$path") ;;
    esac
    case "$profile/$next" in
      assets/*|docs/*) profile=$next ;;
      "$next/$next") ;;
      face/dna|dna/face) profile=dna ;;
      compiler/verification|verification/compiler) profile=compiler ;;
      *) echo full; return ;;
    esac
  done <<< "$changed"
  echo "$profile"
}

# Shadow mode for a registry-driven Lean selector (nothing it says changes
# the plan). scripts/lean-reads.txt, generated from the graph registry
# (crates/hale-graph: lean_reads), lists every path whose change reaches
# the Lean emitter through a family it reads. On a compiler-profile diff
# that touches none of them, Lean could have been skipped: `skip`. The
# verification and full profiles always run it: `run`. A profile with no
# Lean job either way: `n/a`. An unreadable list or diff: `run`.
here=$(cd "$(dirname "$0")" && pwd)
lean_shadow() {
  local base=$1 head=$2 profile=$3 list="$here/lean-reads.txt" changed path entry
  case "$profile" in
    verification|full) echo run; return ;;
    compiler) ;;
    *) echo n/a; return ;;
  esac
  if [[ ! -r $list || $base == - ]] ||
     ! changed=$(git -c core.quotePath=true diff --no-renames --name-only "$base...$head" --); then
    echo run
    return
  fi
  while IFS= read -r path; do
    # A verification input in a mixed diff keeps Lean, whatever the list says.
    [[ $(path_kind "$path") == verification ]] && { echo run; return; }
    while IFS= read -r entry; do
      [[ -z $entry || $entry == \#* ]] && continue
      if [[ $entry == */ ]]; then
        [[ $path == "$entry"* ]] && { echo run; return; }
      elif [[ $path == "$entry" ]]; then
        echo run; return
      fi
    done < "$list"
  done <<< "$changed"
  echo skip
}

# Only development events can narrow the plan. A missing base, a rewrite of
# main, and all other events (including schedule and dispatch) run in full.
event_profile() {
  local base target
  case "$GITHUB_EVENT_NAME" in
    pull_request)
      target=$(jq -r '.pull_request.base.ref' "$GITHUB_EVENT_PATH")
      if [[ $target == releases ]]; then
        if ! jq -e '.repository.full_name != null and .pull_request.head.ref == "main" and
                    .pull_request.head.repo.full_name == .repository.full_name' "$GITHUB_EVENT_PATH" >/dev/null; then
          echo '::error::Only the main branch in this repository can promote releases.' >&2
          return 1
        fi
      elif [[ $target == main ]]; then
        base=$(jq -r '.pull_request.base.sha' "$GITHUB_EVENT_PATH")
        echo "$(classify "$base" HEAD) $base HEAD"
        return
      fi ;;
    merge_group)
      target=$(jq -r '.merge_group.base_ref' "$GITHUB_EVENT_PATH")
      if [[ $target == refs/heads/main || $target == main ]]; then
        # The previous speculative group may be base_sha. Include earlier
        # pending changes too, even when the last PR is only README art.
        base=$(jq -r '.merge_group.base_sha' "$GITHUB_EVENT_PATH")
        if base=$(git merge-base "$base" refs/remotes/origin/main); then
          echo "$(classify "$base" HEAD) $base HEAD"
          return
        fi
      fi ;;
    push)
      if [[ $GITHUB_REF == refs/heads/main ]]; then
        base=$(jq -r '.before' "$GITHUB_EVENT_PATH")
        if git merge-base --is-ancestor "$base" HEAD; then
          echo "$(classify "$base" HEAD) $base HEAD"
          return
        fi
      fi ;;
  esac
  echo "full - -"
}

if [[ ${1:-} == --event ]]; then
  decision=$(event_profile)
  read -r profile shadow_base shadow_head <<< "$decision"
else
  profile=$(classify "${1:-}" "${2-HEAD}")
  shadow_base=${1:--} shadow_head=${2-HEAD}
fi
case "$profile" in
  assets|docs|face|dna|verification|compiler|full) ;;
  *) echo 'invalid CI profile' >&2; exit 1 ;;
esac

jobs=(scope fragments)
if [[ $profile != assets ]]; then jobs+=(quick-build quick); fi
# The CLI shards already run the embedded-spec test on code changes.
case "$profile" in
  docs|face|full) jobs+=(docs) ;;
esac
case "$profile" in
  verification|dna|compiler|full) jobs+=(build-cli cli) ;;
esac
case "$profile" in
  verification|compiler|full)
    jobs+=(lean)
    # The full differential corpus already gates the PR. Keep replay and
    # the differential sample on scoped queue entries and main pushes.
    if [[ $profile == full || ${1:-} != --event || $GITHUB_EVENT_NAME == pull_request ]]; then
      jobs+=(corpus)
    fi ;;
esac
case "$profile" in
  face|dna|compiler|full) jobs+=(face-api face-browser) ;;
esac
case "$profile" in
  dna|compiler|full) jobs+=(dna) ;;
esac
case "$profile" in
  compiler|full) jobs+=(build-codegen codegen tsan asan) ;;
esac
if [[ $profile == full ]]; then jobs+=(cross parity genmc); fi

echo "profile=$profile"
printf 'jobs='
jq -cn --args '$ARGS.positional' "${jobs[@]}"

# The two macOS checks share this decision with their required gate.
matrix=true
proofs=true
if [[ ${1:-} == --event ]]; then
  case "$GITHUB_EVENT_NAME" in
    pull_request|merge_group)
      target=$(jq -r '.pull_request.base.ref // .merge_group.base_ref' "$GITHUB_EVENT_PATH")
      if [[ $target == main || $target == refs/heads/main ]]; then
        matrix=false
        proofs=false
      fi ;;
    push)
      case "$profile" in
        assets|docs|face) matrix=false; proofs=false ;;
        verification) matrix=false ;;
        dna) proofs=false ;;
      esac ;;
  esac
fi
echo "matrix=$matrix"
echo "proofs=$proofs"
echo "lean_shadow=$(lean_shadow "$shadow_base" "$shadow_head" "$profile")"
