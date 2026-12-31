#!/bin/bash
# Purpose: Print the part of a package name that identifies the source.
# Rationale: Every package type takes its name from here, so they cannot disagree.
# Constraints: [-<tag>]~git<YYYYMMDD>.<commit>[.dirty], see .rules/claude/packaging.md
# Reference: Req: PKG-008, plans/20261231_163812_release-installers.md
#
# Usage: build-id.sh [DIR]. RELEASE_TAG selects one of several tags on the same commit.
set -euo pipefail
fail() { echo "build-id: $*" >&2; exit 1; }

cd "${1:-$(dirname "$0")/..}"
# A copy without .git inside another repository must not take the identity of that repository.
prefix=$(git rev-parse --show-prefix 2>/dev/null) && [ -z "$prefix" ] ||
    fail "$PWD is not the root of a Git repository"
commit=$(git rev-parse --verify --quiet 'HEAD^{commit}') || fail "there is no commit"
date=$(TZ=UTC git show -s --format=%cd --date=format-local:%Y%m%d HEAD)

mapfile -t tags < <(git tag --points-at HEAD)
tag=${RELEASE_TAG:-}
if [ -n "$tag" ]; then
    printf '%s\n' "${tags[@]}" | grep -Fxq -- "$tag" || fail "tag $tag is not on this commit"
elif [ "${#tags[@]}" -gt 1 ]; then
    fail "several tags on this commit, select one with RELEASE_TAG: ${tags[*]}"
else
    tag=${tags[0]:-}
fi

changes=$(git status --porcelain --untracked-files=normal --ignore-submodules=none)
echo "${tag:+-$tag}~git$date.${commit:0:12}${changes:+.dirty}"
