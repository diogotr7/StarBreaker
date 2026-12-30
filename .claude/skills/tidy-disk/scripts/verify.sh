#!/usr/bin/env bash
# tidy-disk post-cleanup verification. Exits non-zero naming the first failing check.
set -euo pipefail
fail() { echo "FAIL: $*" >&2; exit 1; }

[ "$#" -eq 1 ] || fail "usage: verify.sh <pre-cleanup survey.json>"
survey="$(realpath -- "$1")"
scripts="$(dirname -- "$0")"

echo "== protected inventory"
# Keep the invocation path so Python can check for linked ancestors.
uv run --no-project python "$scripts/survey.py" --verify "$survey"

CDPATH= cd -P -- "$scripts/../../../.." || exit 2   # -> StarBreaker repo root
echo "== df -h ."
df -h . || fail "df"

echo "ALL CHECKS PASSED"
