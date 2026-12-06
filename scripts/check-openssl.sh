#!/usr/bin/env bash
# Refuse a shipped `hale` or toolchain image whose OpenSSL is older than
# 3.5 (the first with the hybrid post-quantum group X25519MLKEM768, which
# std::io::tls offers first), or an image whose OpenSSH is older than 10.
#
#   scripts/check-openssl.sh binary <path>   # a Linux release `hale`, built here
#   scripts/check-openssl.sh binary [--libpath DIR | --sysroot DIR]... <path>
#   scripts/check-openssl.sh image <ref>     # a toolchain image
#   scripts/check-openssl.sh --self-test     # the checker against canned subjects
#
# binary: the file is a readable ELF executable or shared object; nothing
# it loads, directly or through another library, is libssl or libcrypto;
# and the version it carries (OpenSSL's own "OpenSSL X.Y.Z <day> <Mon>
# <year>" text, linked in with libcrypto as a string of its own) is at
# least 3.5. The release links OpenSSL statically (scripts/openssl-static.sh);
# a binary that loads libssl.so.3 gets whatever the machine it lands on
# has, 3.0 on Ubuntu 24.04 and Debian 12, and is refused whatever this
# machine's is. What it loads is read three ways:
#   - a static ELF (no dynamic section) loads nothing;
#   - with --libpath/--sysroot, its NEEDED libraries (`readelf -d`) are
#     found in those directories and theirs read in turn, the whole tree;
#     a library not found there is a refusal;
#   - otherwise the binary must be this machine's architecture, and `ldd`
#     (which may run the binary's loader: check only binaries built here)
#     resolves the tree; ldd failing, or a library it cannot find, is a
#     refusal. Another architecture with no library path is refused.
# What the check cannot inspect is refused, never passed on its version
# text alone. Needs readelf (binutils), and ldd for the native case.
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

# elf_dynamic <file>: `readelf -d` of an ELF executable or shared object;
# anything else, or a file readelf cannot read, is a refusal. In a command
# substitution: callers add `|| exit 1`.
elf_dynamic() {
  local f=$1 hdr type dyn
  [ -e "$f" ] || fail "$f: no such file"
  { [ -f "$f" ] && [ -r "$f" ]; } || fail "$f: not a readable file"
  hdr=$(LC_ALL=C readelf -h "$f" 2>&1) || fail "$f is not an ELF file: $hdr"
  type=$(sed -nE 's/^ *Type: *([A-Z]+).*/\1/p' <<<"$hdr")
  case "$type" in
    EXEC | DYN) ;;
    *) fail "$f is an ELF of type ${type:-unknown}, not an executable or shared object" ;;
  esac
  dyn=$(LC_ALL=C readelf -d "$f" 2>&1) || fail "$f: readelf cannot read its dynamic section: $dyn"
  if grep -q 'readelf: Error' <<<"$dyn"; then
    fail "$f: readelf cannot read its dynamic section: $dyn"
  fi
  printf '%s\n' "$dyn"
}

needed_in() { sed -nE 's/.*\(NEEDED\).*\[([^]]*)\].*/\1/p'; }
elf_machine() { LC_ALL=C readelf -h "$1" 2>/dev/null | sed -nE 's/^ *Machine: *(.*[^ ]) *$/\1/p'; }
is_openssl() { grep -Eq '(^|/)lib(ssl|crypto)\.so'; }

# What readelf calls this machine's architecture (empty: one not known here).
host_machine() {
  case "$(uname -m)" in
    x86_64 | amd64) echo "Advanced Micro Devices X86-64" ;;
    aarch64 | arm64) echo "AArch64" ;;
  esac
}

# walk_tree <bin> <machine> <needed...>: every library the tree needs, found
# in LIBPATH (a file of <machine>), its NEEDED read in turn.
walk_tree() {
  local bin=$1 machine=$2 queue=() seen=" " item name via d path found sub
  shift 2
  for name in "$@"; do queue+=("$name|$bin"); done
  while [ ${#queue[@]} -gt 0 ]; do
    item=${queue[0]}
    queue=("${queue[@]:1}")
    name=${item%%|*} via=${item#*|}
    case "$seen" in *" $name "*) continue ;; esac
    seen+="$name "
    if is_openssl <<<"$name"; then
      fail "$bin loads OpenSSL dynamically through $via (needs $name), so it runs with the machine's: link it statically against scripts/openssl-static.sh's"
    fi
    found=
    for d in "${LIBPATH[@]}"; do
      path=$d/$name
      if [ -f "$path" ] && [ "$(elf_machine "$path")" = "$machine" ]; then found=$path; break; fi
    done
    [ -n "$found" ] || fail "$bin: $name (needed by $via) is in no --libpath/--sysroot directory for $machine, so what it loads cannot be inspected"
    sub=$(elf_dynamic "$found" | needed_in) || exit 1
    while IFS= read -r d; do
      if [ -n "$d" ]; then queue+=("$d|$found"); fi
    done <<<"$sub"
  done
}

check_binary() {
  local bin=$1 machine dyn needed linkage versions v out
  command -v readelf >/dev/null || fail "readelf (binutils) is needed to inspect $bin"
  dyn=$(elf_dynamic "$bin") || exit 1
  machine=$(elf_machine "$bin")
  if grep -q 'There is no dynamic section' <<<"$dyn"; then
    linkage="static"
  else
    needed=$(needed_in <<<"$dyn")
    if is_openssl <<<"$needed"; then
      fail "$bin loads OpenSSL dynamically, so it runs with the machine's (3.0 on Ubuntu 24.04): link it statically against scripts/openssl-static.sh's (OPENSSL_STATIC=1 OPENSSL_DIR=<prefix>); it needs: $(tr '\n' ' ' <<<"$needed")"
    fi
    # a library path the caller named is the tree's only source, even
    # when it names no directory that exists (an empty or mistyped
    # --sysroot): the host's libraries never stand in for the target's
    if [ "$PATHS_GIVEN" = 1 ]; then
      # shellcheck disable=SC2046 # one NEEDED name per word
      walk_tree "$bin" "$machine" $(tr '\n' ' ' <<<"$needed")
      linkage="needs $(tr '\n' ' ' <<<"$needed" | sed 's/ *$//'), none of them OpenSSL through the library path"
    elif [ -n "$(host_machine)" ] && [ "$machine" = "$(host_machine)" ]; then
      out=$(ldd "$bin" 2>&1) || fail "$bin: ldd failed, so what it loads cannot be inspected: $out"
      if grep -q 'not found' <<<"$out"; then
        fail "$bin: ldd cannot find a library it needs, so what it loads cannot be inspected: $(grep 'not found' <<<"$out" | tr -s ' \t\n' ' ')"
      fi
      if grep -Eq '(^|[[:space:]/])lib(ssl|crypto)\.so' <<<"$out"; then
        fail "$bin loads OpenSSL dynamically through a library it needs, so it runs with the machine's (ldd): $(grep -E 'lib(ssl|crypto)\.so' <<<"$out" | tr -s ' \t\n' ' ')"
      fi
      linkage="needs $(tr '\n' ' ' <<<"$needed" | sed 's/ *$//'), no OpenSSL in what ldd resolves"
    else
      fail "$bin is $machine, not this machine's architecture, and no --libpath/--sysroot names where its libraries are: what it loads cannot be inspected"
    fi
  fi
  # OpenSSL_version()'s text is a C string: a NUL ends it, and what comes
  # before it is the end of something else (a NUL, or another datum's
  # bytes: a fully static link put `@@` there), never a word or a space.
  # The same words inside other text (the book `hale` embeds quotes a
  # warning naming OpenSSL 3.0.13) are not it. Newlines become CRs, NULs
  # line ends.
  versions=$(LC_ALL=C tr '\n\0' '\r\n' < "$bin" \
    | LC_ALL=C grep -a -oE '(^|[^[:alnum:][:space:]])OpenSSL [0-9]+\.[0-9]+\.[0-9]+[a-z0-9-]* +[0-9]{1,2} [A-Z][a-z]{2} [0-9]{4}$' \
    | LC_ALL=C sed -E 's/.*OpenSSL ([^ ]+) .*/\1/' | LC_ALL=C sort -u || true)
  [ -n "$versions" ] || fail "$bin carries no OpenSSL version text: is OpenSSL linked in at all?"
  for v in $versions; do
    at_least "$v" "$MIN_OPENSSL" || fail "$bin carries OpenSSL $v; at least $MIN_OPENSSL is required"
  done
  echo "check-openssl: $bin ($machine, $linkage) links OpenSSL statically: $(tr '\n' ' ' <<<"$versions")(>= $MIN_OPENSSL)"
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

# The self-test's ELF files, written byte by byte: an ELF header and, for
# one that needs libraries, a .dynstr, a .dynamic naming them, a .shstrtab,
# the section headers and a PT_DYNAMIC program header. Enough for readelf;
# nothing that runs.
le() { # le <bytes 1-8> <value>: the value, little-endian
  local i out=
  for ((i = 0; i < $1; i++)); do out+=$(printf '\\x%02x' $((($2 >> (8 * i)) & 255))); done
  # shellcheck disable=SC2059 # the escapes are the bytes
  printf "$out"
}
zeros() { head -c "$1" /dev/zero; }
# shdr <name offset> <type> <file offset> <size> <link> <entsize>
shdr() { le 4 "$1"; le 4 "$2"; le 8 0; le 8 0; le 8 "$3"; le 8 "$4"; le 4 "$5"; le 4 0; le 8 1; le 8 "$6"; }
# mkelf <path> <e_type: 1 REL, 2 EXEC, 3 DYN> <e_machine: 62 x86-64, 183 aarch64> [NEEDED (two at most)...]
# With no NEEDED there are no sections or program headers: a static ELF.
mkelf() {
  local path=$1 type=$2 machine=$3 nsec=0 shoff=0 shstrndx=0 phoff=0 nph=0 n len=1 offs=()
  shift 3
  if [ $# -gt 0 ]; then nsec=4 shoff=176 shstrndx=3 phoff=432 nph=1; fi
  {
    printf '\177ELF\2\1\1'
    zeros 9
    le 2 "$type"; le 2 "$machine"; le 4 1; le 8 0; le 8 "$phoff"; le 8 "$shoff"
    le 4 0; le 2 64; le 2 56; le 2 "$nph"; le 2 64; le 2 "$nsec"; le 2 "$shstrndx"
    if [ $# -gt 0 ]; then
      printf '\0' # 64: .dynstr, 32 bytes
      for n in "$@"; do offs+=("$len"); printf '%s\0' "$n"; len=$((len + ${#n} + 1)); done
      zeros $((32 - len))
      for n in 0 1; do # 96: .dynamic, 48 bytes
        if [ -n "${offs[n]:-}" ]; then le 8 1; le 8 "${offs[n]}"; else zeros 16; fi
      done
      zeros 16
      printf '\0.dynstr\0.dynamic\0.shstrtab\0'; zeros 4 # 144: .shstrtab, 32 bytes
      zeros 64 # 176: section headers
      shdr 1 3 64 32 0 0
      shdr 9 6 96 48 1 16
      shdr 18 3 144 32 0 0
      le 4 2; le 4 4; le 8 96; le 8 96; le 8 96; le 8 48; le 8 48; le 8 8 # 432: PT_DYNAMIC
    fi
  } > "$path"
}

# Canned subjects: those ELF files (and files that are not ELF) with
# OpenSSL's version text after them, as a C string (after a NUL or other
# data's bytes) or inside other text, some needing libraries from a
# library path of such files; a stand-in `ldd` and `docker` on PATH answer
# as a native binary's loader and an image would. Each case must pass or fail as named.
self_test() {
  local dir rc=0 n=0
  dir=$(mktemp -d "${TMPDIR:-/tmp}/check-openssl-XXXXXX")
  trap 'chmod -R u+rwX "$dir"; rm -rf "$dir"' RETURN
  mkdir "$dir/bin"
  # docker run --rm --entrypoint <tool> <image> <args...>; the image's name
  # says what it has: <openssl>-<headers>-<openssh>
  cat > "$dir/bin/docker" <<'STUB'
#!/bin/sh
tool=$4 img=$5
lib=$(echo "$img" | cut -d- -f1) hdr=$(echo "$img" | cut -d- -f2) ssh=$(echo "$img" | cut -d- -f3)
case "$tool" in
  openssl) echo "OpenSSL $lib 1 Jul 2025 (Library: OpenSSL $lib 1 Jul 2025)" ;;
  sh) printf '# define OPENSSL_VERSION_STR "%s"\n' "$hdr" ;;
  ssh) echo "OpenSSH_${ssh} Ubuntu-1, OpenSSL $lib 1 Jul 2025" >&2 ;;
esac
STUB
  # ldd as it answers for the native fixtures, by name; anything else is
  # not a program it can resolve
  cat > "$dir/bin/ldd" <<'STUB'
#!/bin/sh
case "$1" in
  *native-ldd-clean*) printf '\tlibfoo.so => /usr/lib/libfoo.so (0x0)\n\tlibc.so.6 => /usr/lib/libc.so.6 (0x0)\n' ;;
  *native-ldd-ssl*) printf '\tlibfoo.so => /usr/lib/libfoo.so (0x0)\n\tlibssl.so.3 => /usr/lib/libssl.so.3 (0x0)\n\tlibc.so.6 => /usr/lib/libc.so.6 (0x0)\n' ;;
  *native-ldd-notfound*) printf '\tlibfoo.so => not found\n\tlibc.so.6 => /usr/lib/libc.so.6 (0x0)\n' ;;
  *) echo "	not a dynamic executable" >&2; exit 1 ;;
esac
STUB
  chmod +x "$dir/bin/docker" "$dir/bin/ldd"
  # mk <name> <e_type> <e_machine> <version text, printf escapes> [NEEDED...]
  mk() {
    local name=$1 type=$2 machine=$3 text=$4
    shift 4
    mkelf "$dir/$name" "$type" "$machine" "$@"
    # shellcheck disable=SC2059 # the escapes are the bytes
    printf "$text" >> "$dir/$name"
  }
  local v358='\0OpenSSL 3.5.8 1 Jul 2025\0'
  mk static-3.5.8 2 62 "$v358"
  mk static-pie-3.5.8 3 62 "$v358"
  mk static-3.6.0 2 62 '\360\200OpenSSL 3.6.0 1 Oct 2025\0'
  mk static-3.0.13 2 62 '\0OpenSSL 3.0.13 30 Jan 2024\0'
  mk static-mixed 2 62 "$v358"'...\0OpenSSL 1.1.1w 11 Sep 2023\0'
  mk static-quoted 2 62 '\0... and links OpenSSL 3.0.13 30 Jan 2024, which ...'"$v358"
  mk static-quoted-ends 2 62 '\0... links OpenSSL 3.0.13 30 Jan 2024\0'"$v358"
  mk static-quoted-line 2 62 '\0...\nOpenSSL 3.0.13 30 Jan 2024\n...'"$v358"
  mk static-after-data 2 62 '\0\200\377\0\0@@OpenSSL 3.5.8 1 Jul 2025\0'
  mk static-none 2 62 '\0... links OpenSSL 3.5.8 1 Jul 2025 in a sentence\0'
  mk aarch64-static-3.5.8 2 183 "$v358"
  mk aarch64-object-3.5.8 1 183 "$v358"
  mk needs-libc-3.5.8 3 62 "$v358" libc.so.6
  mk needs-libssl-3.5.8 3 62 "$v358" libssl.so.3 libc.so.6
  mk aarch64-needs-libcrypto-3.5.8 2 183 "$v358" libcrypto.so.3
  printf 'not an ELF\0OpenSSL 3.5.8 1 Jul 2025\0' > "$dir/not-elf-3.5.8"
  printf '\0OpenSSL 3.5.8 1 Jul 2025\0' > "$dir/only-version-3.5.8"
  cp "$dir/static-3.5.8" "$dir/unreadable-3.5.8"
  chmod 000 "$dir/unreadable-3.5.8"
  # a library path: OpenSSL one library away (libfoo), or not (libbar,
  # libloop, which needs itself), and a library for another machine
  mkdir "$dir/lib"
  mkelf "$dir/lib/libfoo.so" 3 62 libssl.so.3 libc.so.6
  mkelf "$dir/lib/libbar.so" 3 62 libc.so.6
  mkelf "$dir/lib/libloop.so" 3 62 libloop.so libbar.so
  mkelf "$dir/lib/libc.so.6" 3 62
  mkelf "$dir/lib/libother.so" 3 183
  mk via-libfoo-3.5.8 2 62 "$v358" libfoo.so libc.so.6
  mk via-libbar-3.5.8 2 62 "$v358" libbar.so libc.so.6
  mk via-libloop-3.5.8 3 62 "$v358" libloop.so
  mk via-missing-3.5.8 2 62 "$v358" libmissing.so
  mk via-other-machine-3.5.8 2 62 "$v358" libother.so
  # this machine's architecture, resolved by (the stand-in) ldd, and the
  # other one, which nothing here resolves
  local hm=62 om=183
  case "$(uname -m)" in aarch64 | arm64) hm=183 om=62 ;; esac
  mk native-ldd-clean-3.5.8 3 "$hm" "$v358" libfoo.so libc.so.6
  mk native-ldd-ssl-3.5.8 3 "$hm" "$v358" libfoo.so libc.so.6
  mk native-ldd-notfound-3.5.8 3 "$hm" "$v358" libfoo.so libc.so.6
  mk native-ldd-fails-3.5.8 3 "$hm" "$v358" libc.so.6
  mk foreign-no-libpath-3.5.8 2 "$om" "$v358" libc.so.6

  local case want got subject args
  for case in "binary static-3.5.8 pass" "binary static-pie-3.5.8 pass" \
              "binary static-3.6.0 pass" "binary static-3.0.13 fail" \
              "binary static-mixed fail" "binary static-quoted pass" \
              "binary static-quoted-ends pass" "binary static-quoted-line pass" \
              "binary static-after-data pass" \
              "binary static-none fail" "binary aarch64-static-3.5.8 pass" \
              "binary aarch64-object-3.5.8 fail" "binary needs-libc-3.5.8 pass lib" \
              "binary via-libfoo-3.5.8 fail lib" "binary via-libbar-3.5.8 pass lib" \
              "binary via-libloop-3.5.8 pass lib" "binary via-missing-3.5.8 fail lib" \
              "binary via-other-machine-3.5.8 fail lib" "binary via-libbar-3.5.8 fail" \
              "binary native-ldd-clean-3.5.8 pass" "binary native-ldd-ssl-3.5.8 fail" \
              "binary native-ldd-notfound-3.5.8 fail" "binary native-ldd-fails-3.5.8 fail" \
              "binary foreign-no-libpath-3.5.8 fail" \
              "binary native-ldd-clean-3.5.8 fail emptyroot" \
              "binary needs-libssl-3.5.8 fail" "binary aarch64-needs-libcrypto-3.5.8 fail" \
              "binary not-elf-3.5.8 fail" "binary only-version-3.5.8 fail" \
              "binary unreadable-3.5.8 fail" "binary missing-3.5.8 fail" \
              "image 3.5.5-3.5.5-10.2p1 pass" "image 3.6.0-3.6.0-10.0p1 pass" \
              "image 3.0.13-3.0.13-9.6p1 fail" "image 3.5.5-3.0.13-10.2p1 fail" \
              "image 3.5.5-3.5.5-9.6p1 fail" "image 4.0.0-4.0.0-11.0p1 pass"; do
    # shellcheck disable=SC2086 # mode, subject, verdict, and `lib` for --libpath
    set -- $case
    subject=$2 want=$3 args=()
    [ "$1" = binary ] && subject="$dir/$2"
    [ "${4:-}" = lib ] && args=(--libpath "$dir/lib")
    # an empty sysroot: nothing to resolve against, and no falling back
    # to the host's ldd (#2313 review)
    [ "${4:-}" = emptyroot ] && mkdir -p "$dir/emptyroot" && args=(--sysroot "$dir/emptyroot")
    # root reads a file whatever its mode
    if [ "$2" = unreadable-3.5.8 ] && [ -r "$subject" ]; then
      echo "self-test: $2 not run (this user reads it anyway)"
      continue
    fi
    n=$((n + 1))
    if PATH="$dir/bin:$PATH" bash "$0" "$1" "${args[@]}" "$subject" >/dev/null 2>&1; then got=pass; else got=fail; fi
    if [ "$got" != "$want" ]; then echo "self-test: $1 $2 should $want, did $got"; rc=1; fi
  done
  [ "$rc" -eq 0 ] && echo "check-openssl: self-test passed ($n cases)"
  return "$rc"
}

case "${1:-}" in
  binary)
    shift
    LIBPATH=()
    PATHS_GIVEN=0
    while [ $# -gt 1 ]; do
      case "$1" in
        --libpath) PATHS_GIVEN=1; LIBPATH+=("${2:?--libpath needs a directory}"); shift 2 ;;
        --sysroot)
          PATHS_GIVEN=1
          for d in "${2:?--sysroot needs a directory}"/{lib,lib64,usr/lib,usr/lib64} \
                   "$2"/lib/*-linux-gnu* "$2"/usr/lib/*-linux-gnu*; do
            if [ -d "$d" ]; then LIBPATH+=("$d"); fi
          done
          shift 2 ;;
        *) break ;;
      esac
    done
    [ $# -eq 1 ] || { echo "usage: $0 binary [--libpath DIR | --sysroot DIR]... <path>" >&2; exit 2; }
    check_binary "$1" ;;
  image) check_image "${2:?usage: $0 image <ref>}" ;;
  --self-test) self_test ;;
  *) echo "usage: $0 binary <path> | image <ref> | --self-test" >&2; exit 2 ;;
esac
