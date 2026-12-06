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
# holds this build (its BUILD stamp names the pin, the target and the
# openssldir) is left as it is, so a CI cache of the prefix is enough.
#
# Needs: curl, perl, make, a C compiler, and sha256sum or shasum.
set -euo pipefail

# The pin. The hash was taken from the release tarball on 2026-09-21;
# bump the version and the hash together.
OPENSSL_VERSION=3.5.8
OPENSSL_SHA256=a8f84a39918ec6415ce765d9b429d313ba97b8143169c172e734b9514464f5b2

openssldir=
if [ "${1:-}" = "--openssldir" ]; then
  openssldir=${2:?--openssldir needs a directory}
  shift 2
fi
prefix=${1:-}
target=${2:-}
if [ -z "$prefix" ]; then
  echo "usage: $0 [--openssldir DIR] <prefix> [<OpenSSL Configure target>]" >&2
  exit 2
fi

for tool in curl perl make; do
  command -v "$tool" >/dev/null || { echo "$0: \`$tool\` is needed" >&2; exit 1; }
done

mkdir -p "$prefix"
prefix=$(cd "$prefix" && pwd)
stamp="openssl $OPENSSL_VERSION target=${target:-host} openssldir=${openssldir:-$prefix/ssl}"
if [ -f "$prefix/lib/libssl.a" ] && [ -f "$prefix/lib/libcrypto.a" ] \
   && [ "$(cat "$prefix/BUILD" 2>/dev/null)" = "$stamp" ]; then
  echo "OpenSSL $OPENSSL_VERSION already built in $prefix"
  exit 0
fi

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
