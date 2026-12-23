#!/usr/bin/env bash
# Fold the CHANGELOG fragments under unreleased/ into CHANGELOG.md
# beneath the next version's heading.
#
# A change's CHANGELOG entry is not written into CHANGELOG.md; it is
# a fragment, unreleased/<pr-number>.md, worded exactly as it would
# read under `## Unreleased`. Two PRs that merge the same day then
# touch two files instead of one hunk, so the second never has to
# rebase over the first's changelog line.
#
# At release this script gathers the fragments in PR order, appends
# whatever still sits under `## Unreleased` first, and writes them
# all under `## <version> — <headline> (<date>)`. The result is the
# item-level record; the release page (one page at the release's
# altitude, see the v0.21.0 section) is written above it by hand in
# the same release PR. The fragments are `git rm`ed so the release
# commit carries their removal.
#
# Every fragment declares its breaking changes (scripts/changelog-check.sh,
# STABILITY.md): a `### Breaking` section, or a `Breaking: none` line.
# The fold refuses a fragment that declares neither, gathers every
# fragment's `### Breaking` bullets under one `### Breaking` heading at
# the top of the version (`None.` under it when no fragment breaks
# anything, so a release says so either way), and drops the
# `Breaking: none` lines.
#
# Usage:
#   scripts/changelog-fold.sh vX.Y.Z "headline" [YYYY-MM-DD]
set -euo pipefail
cd "$(dirname "$0")/.."

usage='usage: scripts/changelog-fold.sh vX.Y.Z "headline" [YYYY-MM-DD]'
version=${1:?$usage}
headline=${2:?$usage}
date=${3:-$(date +%F)}
changelog=CHANGELOG.md
dir=unreleased

case "$version" in
    v[0-9]*.[0-9]*.[0-9]*) ;;
    *) echo "changelog-fold: version must look like vX.Y.Z, got '$version'" >&2; exit 2 ;;
esac

# Fragments are named by PR number; README.md and anything else in
# the directory is not a fragment.
fragments=()
while IFS= read -r name; do
    [ -n "$name" ] && fragments+=("$dir/$name")
done < <(ls "$dir" 2>/dev/null | grep -E '^[0-9]+\.md$' | sort -n || true)

if [ "${#fragments[@]}" -gt 0 ]; then
    scripts/changelog-check.sh "${fragments[@]}" >/dev/null || {
        echo "changelog-fold: a fragment does not declare its breaking changes (above); fix it first" >&2
        exit 1
    }
fi

unreleased_count=$(grep -c '^## Unreleased$' "$changelog" || true)
if [ "$unreleased_count" -ne 1 ]; then
    echo "changelog-fold: expected exactly one '## Unreleased' heading in $changelog, found $unreleased_count" >&2
    exit 1
fi
if grep -q "^## $version " "$changelog"; then
    echo "changelog-fold: $changelog already has a '## $version' section" >&2
    exit 1
fi

# Split CHANGELOG.md at the Unreleased heading: head (through the
# heading), the Unreleased body (up to the next '## ' heading, blank
# lines at either end trimmed), and the tail (the previous releases).
head_part=$(awk '{ print } /^## Unreleased$/ { exit }' "$changelog")
body_part=$(awk '
    /^## Unreleased$/ { inside = 1; next }
    inside && /^## / { exit }
    inside { print }
' "$changelog" | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}' | sed '/./,$!d')
tail_part=$(awk '
    /^## Unreleased$/ { inside = 1; next }
    inside && /^## / { after = 1 }
    after { print }
' "$changelog")

if [ -z "$body_part" ] && [ "${#fragments[@]}" -eq 0 ]; then
    echo "changelog-fold: nothing to fold (no fragments under $dir/, nothing under '## Unreleased')" >&2
    exit 1
fi

# A fragment's `### Breaking` section runs from its heading to the next
# heading; the rest of the fragment is everything else, less the
# `Breaking: none` line. Blank lines at either end of each are trimmed.
trim_blank='/./,$!d'
breaking_of() {
    awk '/^### Breaking[[:space:]]*$/ { b = 1; next } /^(#|##|###) / { b = 0 } b' "$1" \
        | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}' | sed "$trim_blank"
}
rest_of() {
    # awk re-terminates every line, so a fragment without a trailing
    # newline cannot run into the next one.
    awk '/^### Breaking[[:space:]]*$/ { b = 1; next } /^(#|##|###) / { b = 0 } !b && !/^Breaking: none[[:space:]]*$/' "$1" \
        | sed -e :a -e '/^\n*$/{$d;N;ba' -e '}' | sed "$trim_blank"
}
breaking=""
for f in ${fragments[@]+"${fragments[@]}"}; do
    b=$(breaking_of "$f")
    [ -n "$b" ] && breaking="${breaking:+$breaking
}$b"
done

tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
{
    printf '%s\n\n' "$head_part"
    printf '## %s — %s (%s)\n\n' "$version" "$headline" "$date"
    if [ "${#fragments[@]}" -gt 0 ]; then
        printf '### Breaking\n\n%s\n\n' "${breaking:-None.}"
    fi
    if [ -n "$body_part" ]; then
        printf '%s\n\n' "$body_part"
    fi
    for f in ${fragments[@]+"${fragments[@]}"}; do
        r=$(rest_of "$f")
        [ -n "$r" ] && printf '%s\n\n' "$r"
    done
    printf '%s\n' "$tail_part"
} > "$tmp"
mv "$tmp" "$changelog"
trap - EXIT

if [ "${#fragments[@]}" -gt 0 ]; then
    git rm -q -f -- "${fragments[@]}"
fi

# README.md states the release under "Where the language stands";
# it went stale by ten releases once (downstream handoff), so the
# fold moves it. Exactly one such line, or the fold says so.
readme=README.md
stands=$(grep -c '^Hale is at \*\*v[0-9][0-9.]*\*\* ([0-9-]*) and pre-1.0' "$readme" || true)
if [ "$stands" -gt 1 ]; then
    echo "changelog-fold: expected at most one 'Hale is at **vX.Y.Z** (date) and pre-1.0' line in $readme, found $stands" >&2
    exit 1
fi
# a README that names no release has nothing to go stale
if [ "$stands" -eq 0 ]; then
    echo "$readme names no release: nothing to set"
    exit 0
fi
# a backup suffix glued to -i, so BSD sed (macOS) and GNU sed read it alike;
# a bare `-i -E` on BSD takes `-E` as the suffix and edits nothing
sed -i.fold -E "s/^Hale is at \*\*v[0-9][0-9.]*\*\* \([0-9-]*\) and pre-1\.0/Hale is at **$version** ($date) and pre-1.0/" "$readme"
rm -f "$readme.fold"
grep -q "^Hale is at \*\*$version\*\* ($date) and pre-1.0" "$readme" || { echo "changelog-fold: $readme still does not name $version" >&2; exit 1; }

echo "folded ${#fragments[@]} fragment(s) into $changelog under '## $version — $headline ($date)'"
echo "set $readme: Hale is at $version ($date)"
echo "next: bump the crate version, build the workspace, run scripts/release-lean-manifests.sh $version (GH #2410),"
echo "      write the release page above the item-level list, then review 'git diff'"
