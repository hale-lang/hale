#!/usr/bin/env bash
# release-key.sh — the release key's two operator steps. Run by hand, by the
# operator; CI never runs it.
#
#   scripts/release-key.sh generate [--out <dir>] [--repo-root <dir>]
#   scripts/release-key.sh site-pins <tag> [--from <dir>] [--repo-root <dir>]
#
# generate: a fresh ML-DSA-65 key pair (crates/hale-verify's
#   `hale-release-sign keygen`: PKCS#8 seed-form private PEM, SPKI public
#   PEM — the format `hale fleet keygen` writes). The private key goes to
#   <out> (default: a new private directory under $TMPDIR, never inside the
#   repository), the public key to <repo-root>/release/pubkey. Prints the
#   exact commands that set the repository secret, commit the public key,
#   publish it on the site, and destroy the local private key. Refuses when
#   release/pubkey already exists: rotating the key is removing it first,
#   on purpose.
#
# site-pins: after the first signed release <tag>, the block install.sh
#   carries (hale-lang.org's public/install.sh, "the release key block"):
#   the key, the tag, and the sha256 of each target's hale-verify — each
#   binary first verified against release/pubkey with a hale-verify built
#   here from source, so the pins name only binaries the key signed.
#   Downloads from the release (or reads <dir>, as a test does).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGETS="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin"

die() { echo "release-key: $*" >&2; exit 1; }

tools() {
  (cd "$root" && cargo build --release -q -p hale-verify --features sign --bin hale-release-sign --bin hale-verify) >&2
  local dir="${CARGO_TARGET_DIR:-$root/target}/release"
  SIGNER="$dir/hale-release-sign"
  VERIFY="$dir/hale-verify"
}

sha256_of() {
  if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'; else shasum -a 256 "$1" | awk '{print $1}'; fi
}

generate() {
  local out="" repo="$root"
  while [ $# -gt 0 ]; do
    case "$1" in
      --out) out="$2"; shift 2 ;;
      --repo-root) repo="$2"; shift 2 ;;
      *) die "generate: unknown argument $1" ;;
    esac
  done
  [ -f "$repo/release/pubkey" ] && die "$repo/release/pubkey exists: the release key is made once. To rotate it, remove release/pubkey on purpose first (every toolchain built before then keeps trusting the old key)."
  if [ -z "$out" ]; then
    out="$(mktemp -d "${TMPDIR:-/tmp}/hale-release-key.XXXXXX")"
  else
    mkdir -p "$out"
  fi
  chmod 700 "$out"
  tools
  local said
  said="$("$SIGNER" keygen "$out/release-mldsa65")"
  local id="${said%% *}"
  mkdir -p "$repo/release"
  cp "$out/release-mldsa65.pub.pem" "$repo/release/pubkey"
  local shred_cmd="shred -u"
  [ "$(uname -s)" = Darwin ] && shred_cmd="rm -P"
  cat <<EOF
The release key $id:
  private  $out/release-mldsa65.pem   (0600; the ONLY copy)
  public   $repo/release/pubkey

1. Set the repository secret from the private key (it is read from the file,
   never typed or echoed):

     gh secret set RELEASE_MLDSA65_KEY --repo hale-lang/hale < "$out/release-mldsa65.pem"

2. Keep an offline backup of the private key if the key is to outlive this
   machine (a lost key means a new key and a rotation), then destroy the
   local copy:

     $shred_cmd "$out/release-mldsa65.pem" && rm -rf "$out"

3. Commit the public key in the hale repository (from then on every tag and
   nightly must be signed, and a toolchain built from that commit refuses an
   unsigned release):

     git add release/pubkey && git commit -m "release: the release key $id"

4. Publish it on the site (hale-lang.org): copy it to public/release/pubkey,
   and after the first signed release fill install.sh's key block with

     scripts/release-key.sh site-pins <that release's tag>
EOF
}

site_pins() {
  local tag="${1:-}"
  shift || true
  [ -n "$tag" ] || die "usage: release-key.sh site-pins <tag> [--from <dir>] [--repo-root <dir>]"
  local from="" repo="$root"
  while [ $# -gt 0 ]; do
    case "$1" in
      --from) from="$2"; shift 2 ;;
      --repo-root) repo="$2"; shift 2 ;;
      *) die "site-pins: unknown argument $1" ;;
    esac
  done
  local pubkey="$repo/release/pubkey"
  [ -f "$pubkey" ] || die "no $pubkey: generate the key first"
  tools
  # not local: the EXIT trap runs after this function has returned
  w="$(mktemp -d)"
  trap 'rm -rf "$w"' EXIT
  local t
  for t in $TARGETS; do
    local a="hale-verify-$t"
    if [ -n "$from" ]; then
      cp "$from/$a" "$from/$a.sig" "$w/" || die "no $a (and its .sig) in $from"
    else
      curl -fsSL -o "$w/$a" "https://github.com/hale-lang/hale/releases/download/$tag/$a" || die "$tag has no $a"
      curl -fsSL -o "$w/$a.sig" "https://github.com/hale-lang/hale/releases/download/$tag/$a.sig" || die "$tag has no $a.sig"
    fi
    "$VERIFY" "$pubkey" "$w/$a" "$w/$a.sig" >/dev/null || die "$tag's $a is not signed by release/pubkey"
  done
  echo "HALE_RELEASE_PUBKEY='$(cat "$pubkey")'"
  echo "HALE_VERIFY_TAG='$tag'"
  for t in $TARGETS; do
    echo "HALE_VERIFY_SHA256_${t//-/_}='$(sha256_of "$w/hale-verify-$t")'"
  done
}

case "${1:-}" in
  generate) shift; generate "$@" ;;
  site-pins) shift; site_pins "$@" ;;
  *) die "usage: release-key.sh generate [--out <dir>] [--repo-root <dir>] | site-pins <tag> [--from <dir>] [--repo-root <dir>]" ;;
esac
