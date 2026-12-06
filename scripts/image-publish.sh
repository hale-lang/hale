#!/usr/bin/env bash
# image-publish.sh — join the per-architecture images into one manifest list,
# sign its digest, and only then put it under the public tags
# (build-image.yml's merge job).
#
#   scripts/image-publish.sh <repo> <name> <publish> <digests-dir> <tag>...
#   scripts/image-publish.sh --self-test
#
#   <repo>         ghcr.io/<owner>/<image>
#   <name>         the release the image belongs to (hale-<name>-image.digest);
#                  empty signs nothing (a smoke run)
#   <publish>      true for a tag's or a nightly's image: release-sign.sh
#                  --publish, so once release/pubkey is committed a missing or
#                  mismatched key fails here
#   <digests-dir>  one empty file per architecture, named by its image's
#                  digest hex (the build job's `Keep the digest`)
#   <tag>...       the public tags (docker/metadata-action's)
#
# The order, so a failure never moves a public tag:
#   1. stage: the manifest list created under a tag of this run's alone,
#      `<repo>:staging-<run>`, and its digest read back from the registry;
#      both architectures must be in it;
#   2. sign: that digest written as <out>/hale-<name>-image.digest (the bytes
#      `sha256:<hex>`, no newline) and signed (scripts/release-sign.sh);
#   3. promote: each public tag created from `<repo>@<digest>` (the staged
#      list itself, copied, never re-joined), then read back: every public
#      tag must answer that same digest.
# A failure in 1 or 2 exits before any public tag is written, so the tags
# keep the image they named before.
#
# Environment: IMAGETOOLS (default `docker buildx imagetools`), RUN (default
# $GITHUB_RUN_ID-$GITHUB_RUN_ATTEMPT), OUT (default image-signature), and
# release-sign.sh's (RELEASE_MLDSA65_KEY, HALE_RELEASE_PUBKEY, HALE_RELEASE_SIGN,
# HALE_VERIFY).
#
# --self-test runs the order against a fake imagetools over a registry in a
# scratch directory, with throwaway keys.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

die() { if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::$*"; fi; echo "image-publish: $*" >&2; exit 1; }

# the manifest's digest a ref answers, from the registry
digest_of() {
  local d
  d="$($IMAGETOOLS inspect "$1" --format '{{json .Manifest}}' | grep -oE '"digest": *"sha256:[0-9a-f]{64}"' | head -n 1 | grep -oE 'sha256:[0-9a-f]{64}')" || true
  [ -n "$d" ] || die "no manifest digest for $1"
  printf '%s' "$d"
}

publish_image() {
  [ $# -ge 5 ] || die "usage: image-publish.sh <repo> <name> <publish> <digests-dir> <tag>..."
  local repo="$1" name="$2" publish="$3" dir="$4"
  shift 4
  local tags=("$@")
  local run="${RUN:-${GITHUB_RUN_ID:-local}-${GITHUB_RUN_ATTEMPT:-$$}}"
  local out="${OUT:-image-signature}"
  local t
  for t in "${tags[@]}"; do
    case "$t" in "$repo":*) ;; *) die "the tag $t is not one of $repo" ;; esac
  done
  local sources=() f
  for f in "$dir"/*; do
    [ -e "$f" ] || continue
    sources+=("$repo@sha256:$(basename "$f")")
  done
  [ "${#sources[@]}" -gt 0 ] || die "no per-architecture digests in $dir"

  # 1. stage
  local staging="$repo:staging-$run"
  $IMAGETOOLS create -t "$staging" "${sources[@]}"
  local digest
  digest="$(digest_of "$staging")"
  local shown
  shown="$($IMAGETOOLS inspect "$staging")"
  printf '%s\n' "$shown"
  grep -q 'linux/amd64' <<<"$shown" || die "$staging has no linux/amd64 image"
  grep -q 'linux/arm64' <<<"$shown" || die "$staging has no linux/arm64 image"
  echo "staged $staging at $digest"

  # 2. sign
  if [ -n "$name" ]; then
    mkdir -p "$out"
    printf '%s' "$digest" > "$out/hale-${name//\//-}-image.digest"
    if [ "$publish" = true ]; then
      "$root/scripts/release-sign.sh" --publish "$out" || die "the image's digest is not signed: no public tag was moved"
    else
      "$root/scripts/release-sign.sh" "$out" || die "the image's digest is not signed: no public tag was moved"
    fi
    rm -f "$out/hale-release-pubkey.pem"
  fi

  # 3. promote exactly the staged list
  for t in "${tags[@]}"; do
    $IMAGETOOLS create -t "$t" "$repo@$digest"
  done
  for t in "${tags[@]}"; do
    [ "$(digest_of "$t")" = "$digest" ] || die "$t does not answer the signed digest $digest"
  done
  echo "published $digest as ${tags[*]}"
}

self_test() {
  local t ok=0
  t="$(mktemp -d)"
  trap 'rm -rf "$t"' RETURN
  fails() { echo "self-test FAILED: $*" >&2; ok=1; }
  # A fake `imagetools` over a registry directory: a ref's file holds the
  # digest it answers; a list's file holds its sources. create of a single
  # `repo@<list digest>` copies that list (same digest), unless
  # FAKE_REDIGEST makes it a new one; every call is logged.
  cat > "$t/imagetools" <<'FAKE'
#!/usr/bin/env bash
set -euo pipefail
reg="$FAKE_REGISTRY"; mkdir -p "$reg/refs" "$reg/lists"
key() { printf '%s' "$1" | tr '/:@' '___'; }
echo "$*" >> "$reg/log"
case "$1" in
  create)
    [ "$2" = -t ] || exit 2
    tag="$3"; shift 3
    if [ $# -eq 1 ] && [ -f "$reg/lists/${1##*@}" ] && [ -z "${FAKE_REDIGEST:-}" ]; then
      d="${1##*@}"
    else
      d="sha256:$(printf '%s\n' "$@" ${FAKE_REDIGEST:+again} | sha256sum | cut -c1-64)"
      printf '%s\n' "$@" > "$reg/lists/$d"
    fi
    printf '%s' "$d" > "$reg/refs/$(key "$tag")"
    ;;
  inspect)
    f="$reg/refs/$(key "$2")"; [ -f "$f" ] || { echo "not found: $2" >&2; exit 1; }
    d="$(cat "$f")"
    if [ "${3:-}" = --format ]; then printf '{"mediaType":"application/vnd.oci.image.index.v1+json","digest":"%s","size":1}\n' "$d"
    else echo "Name: $2"; echo "Digest: $d"; echo "Manifests:"; echo "  Platform: linux/amd64"; echo "  Platform: linux/arm64"; fi
    ;;
  *) exit 2 ;;
esac
FAKE
  chmod +x "$t/imagetools"
  local SIGNER VERIFY
  if [ -n "${HALE_RELEASE_SIGN:-}" ] && [ -n "${HALE_VERIFY:-}" ]; then
    SIGNER="$HALE_RELEASE_SIGN"; VERIFY="$HALE_VERIFY"
  else
    (cd "$root" && cargo build --release -q -p hale-verify --features sign --bin hale-release-sign --bin hale-verify) >&2
    SIGNER="${CARGO_TARGET_DIR:-$root/target}/release/hale-release-sign"
    VERIFY="${CARGO_TARGET_DIR:-$root/target}/release/hale-verify"
  fi
  "$SIGNER" keygen "$t/key" >/dev/null
  "$SIGNER" keygen "$t/other" >/dev/null
  local repo=ghcr.io/x/hale me="$root/scripts/image-publish.sh"
  mkdir -p "$t/digests"
  touch "$t/digests/$(printf amd | sha256sum | cut -c1-64)" "$t/digests/$(printf arm | sha256sum | cut -c1-64)"
  local old
  old="sha256:$(printf old | sha256sum | cut -c1-64)"
  # a registry where the public tags already name an older image
  fresh() {
    rm -rf "$t/reg" "$t/out"; mkdir -p "$t/reg/refs"
    printf '%s' "$old" > "$t/reg/refs/ghcr.io_x_hale_9.9.9"
    printf '%s' "$old" > "$t/reg/refs/ghcr.io_x_hale_latest"
  }
  run() {
    env IMAGETOOLS="$t/imagetools" FAKE_REGISTRY="$t/reg" RUN=7-1 OUT="$t/out" \
      HALE_RELEASE_SIGN="$SIGNER" HALE_VERIFY="$VERIFY" "$@" \
      "$me" "$repo" v9.9.9 true "$t/digests" "$repo:9.9.9" "$repo:latest" >"$t/said" 2>&1
  }
  tag_is() { cat "$t/reg/refs/ghcr.io_x_hale_$1"; }
  local staged

  # signed: staged, signed, then promoted; every public tag the signed digest
  fresh
  run HALE_RELEASE_PUBKEY="$t/key.pub.pem" RELEASE_MLDSA65_KEY="$(cat "$t/key.pem")" || fails "a signed publish failed: $(cat "$t/said")"
  staged="$(tag_is staging-7-1)"
  [ "$(cat "$t/out/hale-v9.9.9-image.digest")" = "$staged" ] || fails "the signed digest is not the staged one"
  "$VERIFY" "$t/key.pub.pem" "$t/out/hale-v9.9.9-image.digest" "$t/out/hale-v9.9.9-image.digest.sig" >/dev/null || fails "the digest's signature does not verify"
  [ "$(tag_is 9.9.9)" = "$staged" ] && [ "$(tag_is latest)" = "$staged" ] || fails "the public tags are not the staged list"
  grep -q "^create -t $repo:9.9.9 $repo@$staged$" "$t/reg/log" || fails "a public tag was not created from the staged digest: $(cat "$t/reg/log")"
  [ "$(grep -n "^create -t $repo:staging-7-1 " "$t/reg/log" | cut -d: -f1)" = 1 ] || fails "staging is not the first write"
  [ -e "$t/out/hale-release-pubkey.pem" ] && fails "the public key rode along"

  # the key committed, no secret, publishing: refused, public tags untouched
  fresh
  run HALE_RELEASE_PUBKEY="$t/key.pub.pem" RELEASE_MLDSA65_KEY="" && fails "an unsigned publish passed"
  [ "$(tag_is 9.9.9)" = "$old" ] && [ "$(tag_is latest)" = "$old" ] || fails "an unsigned publish moved a public tag"
  grep -q "no public tag was moved" "$t/said" || fails "the refusal says nothing: $(cat "$t/said")"

  # a secret that is not the committed key's: refused the same way
  fresh
  run HALE_RELEASE_PUBKEY="$t/key.pub.pem" RELEASE_MLDSA65_KEY="$(cat "$t/other.pem")" && fails "a mismatched key passed"
  [ "$(tag_is 9.9.9)" = "$old" ] && [ "$(tag_is latest)" = "$old" ] || fails "a mismatched key moved a public tag"

  # no release/pubkey yet: nothing signed, promoted all the same
  fresh
  run HALE_RELEASE_PUBKEY="$t/absent" RELEASE_MLDSA65_KEY="" || fails "a publish before the key failed: $(cat "$t/said")"
  [ -e "$t/out/hale-v9.9.9-image.digest.sig" ] && fails "something was signed with no key"
  [ "$(tag_is 9.9.9)" = "$(tag_is staging-7-1)" ] || fails "not promoted before the key exists"

  # a promotion that lands on another digest than the signed one: refused
  fresh
  run HALE_RELEASE_PUBKEY="$t/key.pub.pem" RELEASE_MLDSA65_KEY="$(cat "$t/key.pem")" FAKE_REDIGEST=1 && fails "a re-digested promotion passed"
  grep -q "does not answer the signed digest" "$t/said" || fails "the re-digest refusal says nothing: $(cat "$t/said")"

  if [ "$ok" = 0 ]; then echo "image-publish self-test: ok"; else return 1; fi
}

IMAGETOOLS="${IMAGETOOLS:-docker buildx imagetools}"
case "${1:-}" in
  --self-test) self_test ;;
  "" | -*) die "usage: image-publish.sh <repo> <name> <publish> <digests-dir> <tag>... | --self-test" ;;
  *) publish_image "$@" ;;
esac
