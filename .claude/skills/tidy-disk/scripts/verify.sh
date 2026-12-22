#!/usr/bin/env bash
# tidy-disk post-cleanup verification. Exits non-zero naming the first failing check.
set -euo pipefail
fail() { echo "FAIL: $*" >&2; exit 1; }

[ "$#" -eq 1 ] || fail "usage: verify.sh <pre-cleanup survey.json>"
survey="$(realpath -- "$1")"
scripts="$(dirname -- "$0")"

echo "== bisect ladder"
# Keep the invocation path so Python can check for linked ancestors.
uv run --no-project python "$scripts/survey.py" --verify "$survey"

CDPATH= cd -P -- "$scripts/../../../.." || exit 2   # -> StarBreaker repo root
ws="$(cd .. && pwd)"

echo "== df -h ."; df -h . || fail "df"

echo "== ships/ guards"
[ -d "$ws/ships/dcb_canvas" ] || fail "ships/dcb_canvas missing (live-IR harness guard silently disabled)"
echo "  ok  ships/dcb_canvas present"

echo "== graphify live set"
for f in graphify-out/graph.json graphify-out/manifest.json; do
  [ -e "$f" ] || fail "graphify live set missing: $f"
done
echo "  ok"

echo "ALL CHECKS PASSED"
