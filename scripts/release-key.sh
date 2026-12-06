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
#
# --self-test runs both in a scratch directory with throwaway keys: the
#   cleanup generate prints removes exactly the files it wrote (and the
#   directory only when it made it), an existing non-empty --out and an
#   existing release/pubkey are refused, and site-pins pins only verifiers
#   the key signed. HALE_RELEASE_SIGN and HALE_VERIFY name prebuilt tools
#   (else they are built here).
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGETS="x86_64-unknown-linux-gnu aarch64-unknown-linux-gnu aarch64-apple-darwin"

die() { echo "release-key: $*" >&2; exit 1; }

tools() {
  if [ -n "${HALE_RELEASE_SIGN:-}" ] && [ -n "${HALE_VERIFY:-}" ]; then
    SIGNER="$HALE_RELEASE_SIGN"
    VERIFY="$HALE_VERIFY"
    return
  fi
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
  # the directory is this script's to remove only when it made it; an
  # existing one must be empty, so nothing else of the operator's is in it
  local created=0
  if [ -z "$out" ]; then
    out="$(mktemp -d "${TMPDIR:-/tmp}/hale-release-key.XXXXXX")"
    created=1
  elif [ -e "$out" ]; then
    [ -d "$out" ] || die "--out $out exists and is not a directory"
    [ -z "$(ls -A "$out")" ] || die "--out $out is not empty: name a new or an empty directory"
  else
    mkdir -p "$out"
    created=1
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
  # only the two files keygen wrote, and the directory when this script made it
  local cleanup="$shred_cmd \"$out/release-mldsa65.pem\" && rm \"$out/release-mldsa65.pub.pem\""
  [ "$created" = 1 ] && cleanup="$cleanup && rmdir \"$out\""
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

     $cleanup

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

self_test() {
  tools
  export HALE_RELEASE_SIGN="$SIGNER" HALE_VERIFY="$VERIFY"
  local me="$root/scripts/release-key.sh" t ok=0 out cleanup
  t="$(mktemp -d)"
  trap 'rm -rf "$t"' RETURN
  fails() { echo "self-test FAILED: $*" >&2; ok=1; }
  # the cleanup line generate printed, run as the operator would
  clean() { cleanup="$(grep -E '^     (shred -u|rm -P) ' <<<"$1" | sed 's/^ *//')"; [ -n "$cleanup" ] || { fails "no cleanup line"; return; }; sh -c "$cleanup" || fails "the cleanup failed: $cleanup"; }

  # 1. a new --out: the two files and the directory it made go
  mkdir -p "$t/a/repo"
  out="$("$me" generate --out "$t/a/key" --repo-root "$t/a/repo")" || fails "generate into a new directory: $out"
  [ -f "$t/a/repo/release/pubkey" ] || fails "no release/pubkey written"
  cmp -s "$t/a/repo/release/pubkey" "$t/a/key/release-mldsa65.pub.pem" || fails "release/pubkey is not the generated public key"
  [ "$(stat -c %a "$t/a/key/release-mldsa65.pem" 2>/dev/null || stat -f %Lp "$t/a/key/release-mldsa65.pem")" = 600 ] || fails "the private key is not 0600"
  grep -q 'gh secret set RELEASE_MLDSA65_KEY --repo hale-lang/hale < ' <<<"$out" || fails "no gh secret set line"
  grep -q 'rm -rf' <<<"$out" && fails "the printed cleanup removes a tree: $out"
  clean "$out"
  [ -e "$t/a/key" ] && fails "the directory generate made is still there"

  # 2. an existing empty --out: the two files go, the directory stays
  mkdir -p "$t/b/repo" "$t/b/key"
  out="$("$me" generate --out "$t/b/key" --repo-root "$t/b/repo")" || fails "generate into an empty directory: $out"
  grep -q rmdir <<<"$out" && fails "an existing directory is removed: $out"
  clean "$out"
  [ -d "$t/b/key" ] && [ -z "$(ls -A "$t/b/key")" ] || fails "the existing directory is gone or not empty"

  # 3. a non-empty --out, and a second key: refused, nothing touched
  mkdir -p "$t/c/repo" "$t/c/key"; echo mine > "$t/c/key/notes"
  "$me" generate --out "$t/c/key" --repo-root "$t/c/repo" >/dev/null 2>&1 && fails "a non-empty --out was accepted"
  [ "$(ls -A "$t/c/key")" = notes ] && [ ! -e "$t/c/repo/release/pubkey" ] || fails "a refused generate wrote something"
  "$me" generate --out "$t/c/key2" --repo-root "$t/a/repo" >/dev/null 2>&1 && fails "a second key over release/pubkey was accepted"

  # 4. site-pins: the key block, from verifiers the key signed alone
  "$SIGNER" keygen "$t/k" >/dev/null
  mkdir -p "$t/d/repo/release" "$t/d/rel"
  cp "$t/k.pub.pem" "$t/d/repo/release/pubkey"
  local tg
  for tg in $TARGETS; do printf 'verifier %s' "$tg" > "$t/d/rel/hale-verify-$tg"; "$SIGNER" sign "$t/k.pem" "$t/d/rel/hale-verify-$tg" >/dev/null; done
  out="$("$me" site-pins v9.9.9 --from "$t/d/rel" --repo-root "$t/d/repo")" || fails "site-pins: $out"
  grep -q "^HALE_VERIFY_TAG='v9.9.9'$" <<<"$out" || fails "no tag pin"
  [ "$(grep -c '^HALE_VERIFY_SHA256_' <<<"$out")" = 3 ] || fails "not three verifier pins"
  grep -q "^HALE_RELEASE_PUBKEY='-----BEGIN PUBLIC KEY-----" <<<"$out" || fails "no key"
  printf 'x' >> "$t/d/rel/hale-verify-aarch64-apple-darwin"
  "$me" site-pins v9.9.9 --from "$t/d/rel" --repo-root "$t/d/repo" >/dev/null 2>&1 && fails "a tampered verifier was pinned"

  if [ "$ok" = 0 ]; then echo "release-key self-test: ok"; else return 1; fi
}

case "${1:-}" in
  --self-test) self_test ;;
  generate) shift; generate "$@" ;;
  site-pins) shift; site_pins "$@" ;;
  *) die "usage: release-key.sh generate [--out <dir>] [--repo-root <dir>] | site-pins <tag> [--from <dir>] [--repo-root <dir>]" ;;
esac
