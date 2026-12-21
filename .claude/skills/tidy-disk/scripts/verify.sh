#!/usr/bin/env bash
# tidy-disk post-cleanup verification. Exits non-zero naming the first failing check.
set -euo pipefail
fail() { echo "FAIL: $*" >&2; exit 1; }

[ "$#" -eq 1 ] || fail "usage: verify.sh <pre-cleanup survey.json>"
survey="$(realpath -- "$1")"
cd "$(dirname "$0")/../../../.." || exit 2   # -> StarBreaker repo root
ws="$(cd .. && pwd)"

echo "== df -h ."; df -h . || fail "df"

echo "== bisect ladder"
uv run --no-project python .claude/skills/tidy-disk/scripts/survey.py --verify "$survey"

echo "== ships/ guards"
[ -d "$ws/ships/dcb_canvas" ] || fail "ships/dcb_canvas missing (live-IR harness guard silently disabled)"
echo "  ok  ships/dcb_canvas present"

echo "== graphify live set"
for f in graphify-out/graph.json graphify-out/manifest.json; do
  [ -e "$f" ] || fail "graphify live set missing: $f"
done
echo "  ok"

echo "ALL CHECKS PASSED"
