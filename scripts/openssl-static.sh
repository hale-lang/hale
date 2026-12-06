#!/usr/bin/env bash
# Build the pinned OpenSSL as static libraries into a prefix.
#
#   scripts/openssl-static.sh [--openssldir DIR] <prefix> [<Configure target>]
#
# leaves <prefix>/include/openssl/*.h and <prefix>/lib/{libssl,libcrypto}.a.
# Two callers, one pin:
#
#   - scripts/target-sysroot.sh, for a cross target's sysroot: it exports
#     CC/AR/RANLIB as zig for the target and names OpenSSL's target
#     (linux-aarch64, linux-x86_64).
#   - the Linux release builds (build-binaries.yml, release/Dockerfile), for
#     the `hale` binary itself: no target (Configure takes the host's) and
#     the host's C compiler. `OPENSSL_STATIC=1 OPENSSL_DIR=<prefix>` then
#     has the openssl crate link these archives, so the shipped `hale`
#     carries this OpenSSL instead of loading whatever libssl.so.3 the
#     machine it lands on has (Ubuntu 24.04's and Debian 12's are 3.0).
#
# `--openssldir` is where the libraries look at run time for openssl.cnf
# and the default trust roots (`certs/`, `cert.pem`); unset, it is
# <prefix>/ssl, which only exists on the machine that built it. The release
# build names Debian's and Ubuntu's, /usr/lib/ssl.
#
# Libraries only (no apps, tests, docs or engines). A prefix that already
# holds this build is left as it is, so a CI cache of the prefix is enough.
# "This build" is its BUILD stamp: the pin, the Configure target, the
# openssldir, and a hash of everything else that decides the objects — CC
# as written, the contents of the file it runs (target-sysroot.sh's zig
# wrapper names the zig target and its glibc floor or musl, which share an
# OpenSSL Configure target), what it says to --version, AR, RANLIB, CFLAGS,
# CPPFLAGS and LDFLAGS. Any of those changing rebuilds.
#
#   scripts/openssl-static.sh --stamp [--openssldir DIR] <prefix> [<target>]
#       prints the stamp a build here would write, and builds nothing
#   scripts/openssl-static.sh --self-test
#       the stamp against canned compilers
#
# Needs: curl, perl, make, a C compiler, and sha256sum or shasum.
set -euo pipefail

# The pin. The hash was taken from the release tarball on 2026-09-21;
# bump the version and the hash together.
OPENSSL_VERSION=3.5.8
OPENSSL_SHA256=a8f84a39918ec6415ce765d9b429d313ba97b8143169c172e734b9514464f5b2

sha256() { if command -v sha256sum >/dev/null; then sha256sum; else shasum -a 256; fi | cut -d' ' -f1; }

# What, besides the source, decides the objects (CC/AR/... from the
# environment, as Configure reads them).
toolchain_identity() {
  local cc=${CC:-cc} path
  printf 'CC=%s\nAR=%s\nRANLIB=%s\nCFLAGS=%s\nCPPFLAGS=%s\nLDFLAGS=%s\n' \
    "$cc" "${AR:-}" "${RANLIB:-}" "${CFLAGS:-}" "${CPPFLAGS:-}" "${LDFLAGS:-}"
  path=$(command -v "${cc%% *}" 2>/dev/null || true)
  if [ -n "$path" ] && [ -f "$path" ]; then
    echo "CC file $path:"
    cat "$path"
  fi
  echo "CC --version:"
  # shellcheck disable=SC2086 # CC may carry arguments, as Configure takes it
  $cc --version 2>&1 | head -n 3 || true
}

# stamp <prefix> <target> <openssldir>
stamp_for() {
  local toolchain
  toolchain=$( { echo "$OPENSSL_VERSION $OPENSSL_SHA256 target=$2 openssldir=$3"; toolchain_identity; } | sha256)
  echo "openssl $OPENSSL_VERSION target=${2:-host} openssldir=${3:-$1/ssl} toolchain=$toolchain"
}

# Canned compilers: target-sysroot.sh's wrapper for two glibc floors and
# for musl, at the one path it always has; each case says whether the two
# stamps must match.
self_test() {
  local dir rc=0 a b
  dir=$(mktemp -d "${TMPDIR:-/tmp}/openssl-static-test-XXXXXX")
  trap 'rm -rf "$dir"' RETURN
  wrapper() { printf '#!/bin/sh\nexec zig cc -target %s "$@"\n' "$1" > "$dir/cc"; chmod +x "$dir/cc"; }
  st() { stamp_for "$dir/prefix" linux-x86_64 "${1:-}"; }
  same() { if [ "$a" = "$b" ]; then echo "ok:   $1"; else echo "FAIL: $1 (stamps differ)"; rc=1; fi; }
  differ() { if [ "$a" != "$b" ]; then echo "ok:   $1"; else echo "FAIL: $1 (one stamp for both)"; rc=1; fi; }
  export CC="$dir/cc" AR="zig ar" RANLIB="zig ranlib"
  unset CFLAGS CPPFLAGS LDFLAGS
  wrapper x86_64-linux-gnu.2.39; a=$(st); b=$(st); same "the same inputs twice"
  wrapper x86_64-linux-gnu.2.39; a=$(st); wrapper x86_64-linux-gnu.2.31; b=$(st); differ "glibc floor 2.39 vs 2.31"
  wrapper x86_64-linux-gnu.2.31; a=$(st); wrapper x86_64-linux-musl; b=$(st); differ "gnu vs musl, one Configure target"
  a=$(st); b=$(CFLAGS=-O1 st); differ "CFLAGS"
  a=$(st); b=$(AR="ar" st); differ "AR"
  a=$(st); b=$(st /usr/lib/ssl); differ "openssldir"
  a=$(st); b=$(CC=$dir/missing-cc st); differ "another CC"
  # a prefix whose stamp matches is left as it is
  mkdir -p "$dir/prefix/lib"; : > "$dir/prefix/lib/libssl.a"; : > "$dir/prefix/lib/libcrypto.a"
  st > "$dir/prefix/BUILD"
  if out=$(PATH="/nonexistent:$PATH" bash "$0" "$dir/prefix" linux-x86_64 2>&1) && [[ $out == *"already built"* ]]; then
    echo "ok:   a matching stamp skips the build"
  else
    echo "FAIL: a matching stamp did not skip the build: $out"; rc=1
  fi
  [ "$rc" -eq 0 ] && echo "openssl-static: self-test passed"
  return "$rc"
}

stamp_only=
case "${1:-}" in
  --self-test) self_test; exit ;;
  --stamp) stamp_only=1; shift ;;
esac
openssldir=
if [ "${1:-}" = "--openssldir" ]; then
  openssldir=${2:?--openssldir needs a directory}
  shift 2
fi
prefix=${1:-}
target=${2:-}
if [ -z "$prefix" ]; then
  echo "usage: $0 [--stamp] [--openssldir DIR] <prefix> [<OpenSSL Configure target>] | --self-test" >&2
  exit 2
fi

mkdir -p "$prefix"
prefix=$(cd "$prefix" && pwd)
stamp=$(stamp_for "$prefix" "$target" "$openssldir")
if [ -n "$stamp_only" ]; then
  echo "$stamp"
  exit 0
fi
if [ -f "$prefix/lib/libssl.a" ] && [ -f "$prefix/lib/libcrypto.a" ] \
   && [ "$(cat "$prefix/BUILD" 2>/dev/null)" = "$stamp" ]; then
  echo "OpenSSL $OPENSSL_VERSION already built in $prefix"
  exit 0
fi

for tool in curl perl make; do
  command -v "$tool" >/dev/null || { echo "$0: \`$tool\` is needed" >&2; exit 1; }
done
# A build that does not finish leaves no stamp behind.
rm -f "$prefix/BUILD"

work=$(mktemp -d "${TMPDIR:-/tmp}/hale-openssl-XXXXXX")
trap 'rm -rf "$work"' EXIT

tgz="$work/openssl-$OPENSSL_VERSION.tar.gz"
echo "fetching openssl-$OPENSSL_VERSION.tar.gz" >&2
curl -fsSL "https://github.com/openssl/openssl/releases/download/openssl-$OPENSSL_VERSION/openssl-$OPENSSL_VERSION.tar.gz" -o "$tgz"
if command -v sha256sum >/dev/null; then sum="sha256sum"; else sum="shasum -a 256"; fi
echo "$OPENSSL_SHA256  $tgz" | $sum -c - >/dev/null \
  || { echo "$0: checksum mismatch for openssl-$OPENSSL_VERSION.tar.gz" >&2; exit 1; }
tar xzf "$tgz" -C "$work"

echo "building OpenSSL $OPENSSL_VERSION${target:+ for $target} (a minute or two)"
(
  cd "$work/openssl-$OPENSSL_VERSION"
  # shellcheck disable=SC2086 # $target is one word or none
  ./Configure $target no-shared no-tests no-apps no-docs no-engine \
    --prefix="$prefix" --libdir=lib ${openssldir:+--openssldir="$openssldir"} \
    > "$work/openssl-configure.log" 2>&1 \
    || { cat "$work/openssl-configure.log" >&2; exit 1; }
  make -j"$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)" build_libs \
    > "$work/openssl-build.log" 2>&1 || { tail -40 "$work/openssl-build.log" >&2; exit 1; }
  make install_dev > "$work/openssl-install.log" 2>&1 \
    || { tail -20 "$work/openssl-install.log" >&2; exit 1; }
)
printf '%s\n' "$stamp" > "$prefix/BUILD"
echo "built libssl.a + libcrypto.a (OpenSSL $OPENSSL_VERSION) in $prefix"
