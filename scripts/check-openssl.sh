#!/usr/bin/env bash
# Refuse a shipped `hale` or toolchain image whose OpenSSL is older than
# 3.5 (the first with the hybrid post-quantum group X25519MLKEM768, which
# std::io::tls offers first), or an image whose OpenSSH is older than 10.
#
#   scripts/check-openssl.sh binary <path>   # a Linux release `hale`
#   scripts/check-openssl.sh image <ref>     # a toolchain image
#   scripts/check-openssl.sh --self-test     # the checker against canned subjects
#
# binary: the release links OpenSSL statically (scripts/openssl-static.sh),
# so `ldd` names no libssl or libcrypto, and the version the binary carries
# (OpenSSL's own "OpenSSL X.Y.Z <day> <Mon> <year>" text, linked in with
# libcrypto as a string of its own) is at least 3.5. A binary that loads libssl.so.3 gets whatever
# the machine it lands on has, 3.0 on Ubuntu 24.04 and Debian 12, and is
# refused whatever this machine's is.
#
# image: inside the image, the OpenSSL library (`openssl version`), the
# headers every `hale build` there compiles the TLS runtime against
# (opensslv.h), and `ssh -V`.
#
# The image is run with `docker run --rm --entrypoint <tool>`; it has to
# be pulled or built here already.
set -euo pipefail

MIN_OPENSSL=3.5
MIN_OPENSSH=10.0

# at_least HAVE WANT: whether dotted version HAVE >= WANT (numeric parts)
at_least() {
  local IFS=.
  # shellcheck disable=SC2206 # splitting on . is the point
  local h=($1) w=($2) i
  for i in 0 1 2; do
    local a=${h[i]:-0} b=${w[i]:-0}
    a=${a%%[!0-9]*} b=${b%%[!0-9]*}
    a=${a:-0} b=${b:-0}
    if ((10#$a > 10#$b)); then return 0; fi
    if ((10#$a < 10#$b)); then return 1; fi
  done
  return 0
}

fail() { echo "check-openssl: $*" >&2; exit 1; }

check_binary() {
  local bin=$1
  [ -f "$bin" ] || fail "$bin: no such file"
  local deps
  deps=$(ldd "$bin" 2>&1 || true)
  if grep -Eq 'lib(ssl|crypto)\.so' <<<"$deps"; then
    fail "$bin loads OpenSSL dynamically, so it runs with the machine's (3.0 on Ubuntu 24.04): link it statically against scripts/openssl-static.sh's (OPENSSL_STATIC=1 OPENSSL_DIR=<prefix>)
$(grep -E 'lib(ssl|crypto)\.so' <<<"$deps")"
  fi
  local versions
  # OpenSSL_version()'s text is a C string of its own: no printable byte
  # either side of it (what `strings` prints as a line). The same words
  # inside other text (the book `hale` embeds quotes a warning naming
  # OpenSSL 3.0.13) are not it.
  versions=$(LC_ALL=C tr -c '[:print:]' '\n' < "$bin" \
    | LC_ALL=C grep -a -xE 'OpenSSL [0-9]+\.[0-9]+\.[0-9]+[a-z0-9-]* +[0-9]{1,2} [A-Z][a-z]{2} [0-9]{4}' \
    | awk '{print $2}' | sort -u || true)
  [ -n "$versions" ] || fail "$bin carries no OpenSSL version text: is OpenSSL linked in at all?"
  local v
  for v in $versions; do
    at_least "$v" "$MIN_OPENSSL" || fail "$bin carries OpenSSL $v; at least $MIN_OPENSSL is required"
  done
  echo "check-openssl: $bin links OpenSSL statically: $(tr '\n' ' ' <<<"$versions")(>= $MIN_OPENSSL)"
}

check_image() {
  local img=$1 out lib hdr ssh
  out=$(docker run --rm --entrypoint openssl "$img" version 2>&1) \
    || fail "$img: \`openssl version\` failed: $out"
  # "OpenSSL 3.5.5 27 Jan 2026 (Library: OpenSSL 3.5.5 27 Jan 2026)": the
  # library is what a program loads; the CLI's own version when it is the same.
  lib=$(sed -nE 's/.*Library: OpenSSL ([0-9][^ ]*).*/\1/p' <<<"$out")
  [ -n "$lib" ] || lib=$(sed -nE 's/^OpenSSL ([0-9][^ ]*).*/\1/p' <<<"$out")
  [ -n "$lib" ] || fail "$img: cannot read a version from \`openssl version\`: $out"
  at_least "$lib" "$MIN_OPENSSL" || fail "$img has OpenSSL $lib; at least $MIN_OPENSSL is required"
  out=$(docker run --rm --entrypoint sh "$img" -c 'cat /usr/include/openssl/opensslv.h' 2>&1) \
    || fail "$img: no /usr/include/openssl/opensslv.h (libssl-dev): \`hale build\` there cannot compile the TLS runtime"
  hdr=$(sed -nE 's/^# *define OPENSSL_VERSION_STR "([^"]+)".*/\1/p' <<<"$out")
  [ -n "$hdr" ] || fail "$img: opensslv.h names no OPENSSL_VERSION_STR"
  at_least "$hdr" "$MIN_OPENSSL" || fail "$img has OpenSSL $hdr headers; at least $MIN_OPENSSL is required"
  out=$(docker run --rm --entrypoint ssh "$img" -V 2>&1) || fail "$img: \`ssh -V\` failed: $out"
  ssh=$(sed -nE 's/^OpenSSH_([0-9]+\.[0-9]+).*/\1/p' <<<"$out")
  [ -n "$ssh" ] || fail "$img: cannot read a version from \`ssh -V\`: $out"
  at_least "$ssh" "$MIN_OPENSSH" || fail "$img has OpenSSH $ssh; at least $MIN_OPENSSH is required"
  echo "check-openssl: $img has OpenSSL $lib (headers $hdr), OpenSSH $ssh"
}

# Canned subjects: a stand-in `ldd` and `docker` on PATH answer as a
# binary or image would, and the fixture binaries are files carrying
# OpenSSL's version text as a C string, or inside other text. Each case must pass or fail as named.
self_test() {
  local dir rc=0
  dir=$(mktemp -d "${TMPDIR:-/tmp}/check-openssl-XXXXXX")
  trap 'rm -rf "$dir"' RETURN
  mkdir "$dir/bin"
  cat > "$dir/bin/ldd" <<'EOF'
#!/bin/sh
case "$1" in
  *dynamic*) printf '\tlibssl.so.3 => /lib/x86_64-linux-gnu/libssl.so.3 (0x0)\n\tlibcrypto.so.3 => /lib/x86_64-linux-gnu/libcrypto.so.3 (0x0)\n\tlibc.so.6 => /lib/x86_64-linux-gnu/libc.so.6 (0x0)\n' ;;
  *) printf '\tlibc.so.6 => /lib/x86_64-linux-gnu/libc.so.6 (0x0)\n' ;;
esac
EOF
  # docker run --rm --entrypoint <tool> <image> <args...>; the image's name
  # says what it has: <openssl>-<headers>-<openssh>
  cat > "$dir/bin/docker" <<'EOF'
#!/bin/sh
tool=$4 img=$5
lib=$(echo "$img" | cut -d- -f1) hdr=$(echo "$img" | cut -d- -f2) ssh=$(echo "$img" | cut -d- -f3)
case "$tool" in
  openssl) echo "OpenSSL $lib 1 Jul 2025 (Library: OpenSSL $lib 1 Jul 2025)" ;;
  sh) printf '# define OPENSSL_VERSION_STR "%s"\n' "$hdr" ;;
  ssh) echo "OpenSSH_${ssh} Ubuntu-1, OpenSSL $lib 1 Jul 2025" >&2 ;;
esac
EOF
  chmod +x "$dir/bin/ldd" "$dir/bin/docker"
  printf 'ELF\0OpenSSL 3.5.8 1 Jul 2025\0...' > "$dir/static-3.5.8"
  printf 'ELF\360\200OpenSSL 3.6.0 1 Oct 2025\0...' > "$dir/static-3.6.0"
  printf 'ELF\0OpenSSL 3.0.13 30 Jan 2024\0...' > "$dir/static-3.0.13"
  printf 'ELF\0OpenSSL 3.5.8 1 Jul 2025\0...\0OpenSSL 1.1.1w 11 Sep 2023\0' > "$dir/static-mixed"
  printf 'ELF\0... and links OpenSSL 3.0.13 30 Jan 2024, which ...\0OpenSSL 3.5.8 1 Jul 2025\0' > "$dir/static-quoted"
  printf 'ELF\0... links OpenSSL 3.5.8 1 Jul 2025 in a sentence\0' > "$dir/static-none"
  printf 'ELF\0OpenSSL 3.5.8 1 Jul 2025\0...' > "$dir/dynamic-3.5.8"

  local case want got
  for case in "binary static-3.5.8 pass" "binary static-3.6.0 pass" \
              "binary static-3.0.13 fail" "binary static-mixed fail" \
              "binary static-quoted pass" "binary static-none fail" \
              "binary dynamic-3.5.8 fail" \
              "image 3.5.5-3.5.5-10.2p1 pass" "image 3.6.0-3.6.0-10.0p1 pass" \
              "image 3.0.13-3.0.13-9.6p1 fail" "image 3.5.5-3.0.13-10.2p1 fail" \
              "image 3.5.5-3.5.5-9.6p1 fail" "image 4.0.0-4.0.0-11.0p1 pass"; do
    # shellcheck disable=SC2086 # three words: mode, subject, verdict
    set -- $case
    local subject=$2
    [ "$1" = binary ] && subject="$dir/$2"
    want=$3
    if PATH="$dir/bin:$PATH" bash "$0" "$1" "$subject" >/dev/null 2>&1; then got=pass; else got=fail; fi
    if [ "$got" != "$want" ]; then echo "self-test: $1 $2 should $want, did $got"; rc=1; fi
  done
  [ "$rc" -eq 0 ] && echo "check-openssl: self-test passed (13 cases)"
  return "$rc"
}

case "${1:-}" in
  binary) check_binary "${2:?usage: $0 binary <path>}" ;;
  image) check_image "${2:?usage: $0 image <ref>}" ;;
  --self-test) self_test ;;
  *) echo "usage: $0 binary <path> | image <ref> | --self-test" >&2; exit 2 ;;
esac
