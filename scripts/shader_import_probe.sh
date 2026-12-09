#!/usr/bin/env bash
# Ship import proof for shader retirement: export with --shader-graphs, open the
# package in headless Blender, and count per family how each material is built
# (translated / missing_data / hand_port).
#
# Usage:
#   bash scripts/shader_import_probe.sh <entity> <export_root> [family ...] [--p4k PATH]
#
#   Builds nothing: run scripts/build-release-cli.sh first (the export wrapper
#   refuses a stale binary). Blender: $BLENDER_BIN, else `blender` on PATH,
#   else /snap/bin/blender. A snap Blender has its own /tmp, so TMPDIR is set
#   to the export root. Prints the probe's `PROBE {json}` line and
#   `HAND_PORT: <n>` (the used hand-port materials of the named families).
set -euo pipefail
REPO_ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
ENTITY="${1:?usage: shader_import_probe.sh <entity> <export_root> [family ...] [--p4k PATH]}"
ROOT="${2:?usage: shader_import_probe.sh <entity> <export_root> [family ...] [--p4k PATH]}"
shift 2
FAMILIES=()
EXPORT_ARGS=()
while [ $# -gt 0 ]; do
    case "$1" in
        --p4k) EXPORT_ARGS+=(--p4k "$2"); shift 2 ;;
        *) FAMILIES+=("$1"); shift ;;
    esac
done
BLENDER="${BLENDER_BIN:-$(command -v blender || echo /snap/bin/blender)}"
[ -x "$BLENDER" ] || { echo "no Blender: set BLENDER_BIN" >&2; exit 2; }

mkdir -p "$ROOT"
ROOT="$(cd -- "$ROOT" && pwd)"
bash "$REPO_ROOT/scripts/export_ship.sh" "$ENTITY" "$ROOT" --shader-graphs "${EXPORT_ARGS[@]}" > "$ROOT/export.log" 2>&1 \
    || { tail -5 "$ROOT/export.log"; exit 1; }
tail -1 "$ROOT/export.log"
# The package folder is the display name (`<name>_LOD0_TEX0`), not the DataCore name.
BLEND="$(ls -t "$ROOT"/Packages/*/scene.blend 2>/dev/null | head -1 || true)"
[ -n "$BLEND" ] || { echo "no Packages/*/scene.blend under $ROOT: see $ROOT/export.log" >&2; exit 1; }
echo "package: $BLEND"
TMPDIR="$ROOT" "$BLENDER" -b --factory-startup --python-exit-code 1 \
    --python "$REPO_ROOT/blender_addon/tests/material_source_blender_probe.py" -- "$BLEND" "${FAMILIES[@]}" \
    > "$ROOT/blender.log" 2>&1 || { grep -E "Error|Traceback" -A3 "$ROOT/blender.log" | tail -20; exit 1; }
LINE="$(grep '^PROBE ' "$ROOT/blender.log" || true)"
[ -n "$LINE" ] || { echo "the probe printed no PROBE line: see $ROOT/blender.log" >&2; exit 1; }
echo "$LINE"
echo "HAND_PORT: $(echo "${LINE#PROBE }" | uv run python -c 'import json,sys; print(sum(c.get("hand_port",0) for c in json.load(sys.stdin)["families"].values()))')"
