#!/bin/bash
# Purpose: Check the package names against every row and every refusal of the naming rule.
# Reference: Req: PKG-008, plans/20261231_174216_release-package-names.md
set -euo pipefail
id=$(cd "$(dirname "$0")" && pwd)/build-id.sh
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
unset RELEASE_TAG
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_NOSYSTEM=1 GIT_CEILING_DIRECTORIES=$tmp
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
# The committer date is the next day in UTC, and the author date is another year.
export GIT_AUTHOR_DATE='2020-01-01T00:00:00Z' GIT_COMMITTER_DATE='2026-12-07T23:00:00-0500'

failed=0
check() { # NAME EXPECTED
    local got
    got=$("$id" "$tmp/r" 2>/dev/null) || got=refused
    if [ "$got" = "$2" ]; then echo "ok   $1"; else echo "FAIL $1: $got, expected $2"; failed=1; fi
}
git() { command git -C "$tmp/r" "$@"; }

mkdir "$tmp/r"
check "no Git metadata" refused
git init -q
check "no commit" refused
echo a > "$tmp/r/a"; git add a; git commit -qm a
c=$(git rev-parse HEAD); c=${c:0:12}
check "untagged, clean" "~20261208040000.$c"
echo b > "$tmp/r/b"
check "untagged, untracked file" "~20261208040000.$c.+dirty"
git add b
check "untagged, staged file" "~20261208040000.$c.+dirty"
git rm -qf b
git tag v1.0.0
check "tagged, clean" "-v1.0.0~20261208040000.$c"
echo c > "$tmp/r/a"
check "tagged, changed file" "-v1.0.0~20261208040000.$c.+dirty"
git checkout -q a
git tag -a -m x v1.0.1
check "several tags" refused
RELEASE_TAG=v1.0.1 check "several tags, one selected" "-v1.0.1~20261208040000.$c"
RELEASE_TAG=v9 check "selected tag is elsewhere" refused
git commit -q --allow-empty -m b
c=$(git rev-parse HEAD); c=${c:0:12}
check "several tags on an ancestor, none on the commit" "-v1.0.1~20261208040000.$c"
git tag v1.1.0
git commit -q --allow-empty -m c
c=$(git rev-parse HEAD); c=${c:0:12}
check "latest tag on an ancestor" "-v1.1.0~20261208040000.$c"
mv "$tmp/r" "$tmp/full"
command git clone -q --depth 1 --no-tags "file://$tmp/full" "$tmp/r"
check "no history to find the tag in" refused
rm -rf "$tmp/r"; mv "$tmp/full" "$tmp/r"
mkdir "$tmp/r/copy"
mv "$tmp/r" "$tmp/outer"; ln -s "$tmp/outer/copy" "$tmp/r"
check "copy inside another repository" refused
exit $failed
