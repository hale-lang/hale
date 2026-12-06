#!/usr/bin/env bash
# release-sign.sh — sign a release's assets with the release key (ML-DSA-65,
# FIPS 204, context `hale release v1`; crates/hale-verify has the formats).
#
#   scripts/release-sign.sh [--publish] <dir>
#   scripts/release-sign.sh --self-test
#
# Signs every asset in <dir> (each regular file not ending in .sig): writes
# `<asset>.sig` beside it, then checks every signature with hale-verify
# against release/pubkey, so a secret that is not the committed key's fails
# here rather than in an install. Copies release/pubkey into <dir> as
# `hale-release-pubkey.pem` (not signed: a key vouching for itself says
# nothing).
#
# The key is the repository secret RELEASE_MLDSA65_KEY (a PKCS#8 PEM, seed
# form), in the environment variable of that name; it reaches the signer on
# its stdin and is never written to disk.
#
# The rule (release.yml, nightly.yml, build-image.yml):
#   - release/pubkey absent (before the operator lands the key): nothing is
#     signed; a notice says so; exit 0.
#   - release/pubkey present, no key, --publish (a tag or a nightly that
#     will be published): exit 1 — a release that should be signed never
#     ships unsigned.
#   - release/pubkey present, no key, no --publish (a dispatched smoke
#     run): nothing is signed; a warning says so; exit 0.
#   - both: everything signed and verified; any failure exits 1.
#
# Tools: HALE_RELEASE_SIGN and HALE_VERIFY name the hale-release-sign and
# hale-verify binaries; unset, they are built here
# (`cargo build --release -p hale-verify --features sign`).
# HALE_RELEASE_PUBKEY overrides the key file (the self-test's).
#
# --self-test signs and verifies dummy assets with a throwaway key in a
# scratch directory and checks each rule above.
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
pubkey="${HALE_RELEASE_PUBKEY:-$root/release/pubkey}"

notice() { if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::notice::$*"; else echo "release-sign: $*"; fi; }
warn() { if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::warning::$*"; else echo "release-sign: warning: $*" >&2; fi; }
die() { if [ -n "${GITHUB_ACTIONS:-}" ]; then echo "::error::$*"; fi; echo "release-sign: $*" >&2; exit 1; }

tools() {
  if [ -z "${HALE_RELEASE_SIGN:-}" ] || [ -z "${HALE_VERIFY:-}" ]; then
    (cd "$root" && cargo build --release -q -p hale-verify --features sign --bin hale-release-sign --bin hale-verify) >&2
    local dir="${CARGO_TARGET_DIR:-$root/target}/release"
    HALE_RELEASE_SIGN="${HALE_RELEASE_SIGN:-$dir/hale-release-sign}"
    HALE_VERIFY="${HALE_VERIFY:-$dir/hale-verify}"
  fi
  [ -x "$HALE_RELEASE_SIGN" ] || die "no signer at $HALE_RELEASE_SIGN"
  [ -x "$HALE_VERIFY" ] || die "no verifier at $HALE_VERIFY"
}

sign_dir() {
  local publish="$1" dir="$2"
  [ -d "$dir" ] || die "no directory $dir"
  if [ ! -f "$pubkey" ]; then
    notice "release/pubkey is not in the repository yet: the assets in $dir ship unsigned"
    return 0
  fi
  cp "$pubkey" "$dir/hale-release-pubkey.pem"
  if [ -z "${RELEASE_MLDSA65_KEY:-}" ]; then
    if [ "$publish" = 1 ]; then
      die "release/pubkey is committed but the RELEASE_MLDSA65_KEY secret is not set: a release that should be signed does not ship unsigned"
    fi
    warn "RELEASE_MLDSA65_KEY is not set: $dir is not signed (not published, so not refused)"
    return 0
  fi
  tools
  local assets=()
  local f
  for f in "$dir"/*; do
    [ -f "$f" ] || continue
    case "$f" in *.sig | */hale-release-pubkey.pem) continue ;; esac
    assets+=("$f")
  done
  [ "${#assets[@]}" -gt 0 ] || die "nothing to sign in $dir"
  printf '%s\n' "$RELEASE_MLDSA65_KEY" | "$HALE_RELEASE_SIGN" sign - "${assets[@]}" >/dev/null \
    || die "signing failed"
  for f in "${assets[@]}"; do
    "$HALE_VERIFY" "$pubkey" "$f" "$f.sig" >/dev/null \
      || die "$(basename "$f").sig does not verify against release/pubkey: RELEASE_MLDSA65_KEY is not the committed key's"
  done
  echo "signed ${#assets[@]} assets in $dir with the release key $("$HALE_VERIFY" "$pubkey" "${assets[0]}" "${assets[0]}.sig" | sed 's/.* //')"
}

self_test() {
  tools
  export HALE_RELEASE_SIGN HALE_VERIFY
  local t
  t="$(mktemp -d)"
  trap 'rm -rf "$t"' RETURN
  local me="$root/scripts/release-sign.sh"
  local ok=0
  fails() { echo "self-test FAILED: $*" >&2; ok=1; }
  assets() {
    rm -rf "$t/dist"; mkdir -p "$t/dist"
    printf 'tarball' > "$t/dist/hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz"
    printf 'abc  hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz\n' > "$t/dist/hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz.sha256"
    printf 'verifier' > "$t/dist/hale-verify-x86_64-unknown-linux-gnu"
    printf 'sha256:%064d' 0 > "$t/dist/hale-v9.9.9-image.digest"
  }
  "$HALE_RELEASE_SIGN" keygen "$t/key" >/dev/null
  "$HALE_RELEASE_SIGN" keygen "$t/other" >/dev/null
  local key other
  key="$(cat "$t/key.pem")"
  other="$(cat "$t/other.pem")"

  # 1. no release/pubkey: skipped, exit 0, nothing signed
  assets
  if ! out="$(HALE_RELEASE_PUBKEY="$t/absent" RELEASE_MLDSA65_KEY="$key" "$me" --publish "$t/dist" 2>&1)"; then fails "no pubkey should skip: $out"; fi
  [[ "$out" == *"not in the repository yet"* ]] || fails "no pubkey says nothing: $out"
  ls "$t/dist"/*.sig >/dev/null 2>&1 && fails "no pubkey signed something"

  # 2. pubkey, no key, publishing: refused
  assets
  if out="$(HALE_RELEASE_PUBKEY="$t/key.pub.pem" RELEASE_MLDSA65_KEY="" "$me" --publish "$t/dist" 2>&1)"; then fails "a publish without the secret passed: $out"; fi
  [[ "$out" == *"does not ship unsigned"* ]] || fails "the refusal says why: $out"

  # 3. pubkey, no key, not publishing: warned, exit 0, nothing signed
  assets
  if ! out="$(HALE_RELEASE_PUBKEY="$t/key.pub.pem" RELEASE_MLDSA65_KEY="" "$me" "$t/dist" 2>&1)"; then fails "a smoke run without the secret failed: $out"; fi
  [[ "$out" == *"not signed"* ]] || fails "the smoke run says nothing: $out"
  ls "$t/dist"/*.sig >/dev/null 2>&1 && fails "a smoke run without a key signed something"

  # 4. both: every asset signed, each verifies, the key ships
  assets
  if ! out="$(HALE_RELEASE_PUBKEY="$t/key.pub.pem" RELEASE_MLDSA65_KEY="$key" "$me" --publish "$t/dist" 2>&1)"; then fails "signing failed: $out"; fi
  local n
  n="$(ls "$t/dist"/*.sig | wc -l | tr -d ' ')"
  [ "$n" = 4 ] || fails "expected 4 signatures, got $n"
  cmp -s "$t/dist/hale-release-pubkey.pem" "$t/key.pub.pem" || fails "the public key is not among the assets"
  [ -e "$t/dist/hale-release-pubkey.pem.sig" ] && fails "the public key was signed"
  for f in "$t/dist"/hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz{,.sha256} "$t/dist"/hale-verify-x86_64-unknown-linux-gnu "$t/dist"/hale-v9.9.9-image.digest; do
    "$HALE_VERIFY" "$t/key.pub.pem" "$f" "$f.sig" >/dev/null || fails "$(basename "$f") does not verify"
  done
  head -c 8 "$t/dist/hale-v9.9.9-image.digest.sig" | grep -q '^mldsa65:' || fails "a signature is not an mldsa65: line"

  # 5. a tampered asset, another key: refused by the verifier
  printf 'tarbalL' > "$t/dist/hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz"
  "$HALE_VERIFY" "$t/key.pub.pem" "$t/dist/hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz" "$t/dist/hale-v9.9.9-x86_64-unknown-linux-gnu.tar.gz.sig" >/dev/null 2>&1 \
    && fails "a tampered asset verified"
  "$HALE_VERIFY" "$t/other.pub.pem" "$t/dist/hale-verify-x86_64-unknown-linux-gnu" "$t/dist/hale-verify-x86_64-unknown-linux-gnu.sig" >/dev/null 2>&1 \
    && fails "another key verified"

  # 6. a secret that is not the committed key's: refused
  assets
  if out="$(HALE_RELEASE_PUBKEY="$t/key.pub.pem" RELEASE_MLDSA65_KEY="$other" "$me" --publish "$t/dist" 2>&1)"; then fails "a mismatched secret passed: $out"; fi
  [[ "$out" == *"not the committed key's"* ]] || fails "the mismatch says why: $out"

  if [ "$ok" = 0 ]; then echo "release-sign self-test: ok"; else return 1; fi
}

case "${1:-}" in
  --self-test) self_test ;;
  --publish) [ $# -eq 2 ] || die "usage: release-sign.sh [--publish] <dir>"; sign_dir 1 "$2" ;;
  "" | -*) die "usage: release-sign.sh [--publish] <dir> | --self-test" ;;
  *) [ $# -eq 1 ] || die "usage: release-sign.sh [--publish] <dir>"; sign_dir 0 "$1" ;;
esac
