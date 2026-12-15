#!/usr/bin/env bash
# Regenerate the Lean pilot packages' manifests with the release build
# (GH #2410). The compiler version is an input to a manifest's
# `inputs_digest`, so a release that bumps the version by hand leaves a
# digest this compiler no longer computes, and `--check-lean` refuses the
# package at the tag. Run this on the release branch after the version
# bump and a `cargo build --release` of the whole workspace:
#
#   scripts/release-lean-manifests.sh v0.45.0
#
# It refuses a binary of another version, re-emits every pilot that has a
# committed package, and checks each manifest names the release.
set -euo pipefail
cd "$(dirname "$0")/.."
usage="usage: scripts/release-lean-manifests.sh vX.Y.Z"
version=${1:?$usage}
case "$version" in
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "release-lean-manifests: version must look like vX.Y.Z, got '$version'" >&2; exit 2 ;;
esac
bare=${version#v}
hale=${HALE_BIN:-target/release/hale}
[ -x "$hale" ] || { echo "release-lean-manifests: no $hale; build the workspace first (cargo build --release)" >&2; exit 1; }
built=$("$hale" --version | awk 'NR==1 {print $2}')
[ "$built" = "$bare" ] || { echo "release-lean-manifests: $hale is $built, not $bare; bump the version and rebuild first" >&2; exit 1; }
hale=$(cd "$(dirname "$hale")" && pwd)/$(basename "$hale")
cd tests/lean/pilot
n=0
for pkg in *.lean; do
    [ -d "$pkg" ] || continue
    src=${pkg%.lean}.hl
    [ -f "$src" ] || { echo "release-lean-manifests: $pkg has no $src beside it" >&2; exit 1; }
    out=$("$hale" verify "$src" --lean "$pkg" 2>&1) || { echo "release-lean-manifests: $src did not emit:" >&2; echo "$out" >&2; exit 1; }
    grep -q "\"compiler\": \"$bare\"" "$pkg/MANIFEST.json" || { echo "release-lean-manifests: $pkg/MANIFEST.json does not name compiler $bare" >&2; exit 1; }
    n=$((n + 1))
done
echo "regenerated $n Lean pilot manifest(s) with hale $bare"
