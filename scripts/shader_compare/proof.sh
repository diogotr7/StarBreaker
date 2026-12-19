#!/usr/bin/env bash
# Proof of the shader-compare tools on Blender renders (WOR-1321).
#
#   bash scripts/shader_compare/proof.sh "<export>/Packages/<ship>/scene.blend" <out_dir> [proof.py args]
#
# 1. proof.py in headless Blender: renders a 'screenshot' per shot view and
#    true FOV (60/70/80), solves the camera from a wrong start, checks it.
# 2. compare.py on each case:
#    - screenshot vs again (the same scene rendered twice) must be zero difference;
#    - screenshot vs solved (rendered from the solved camera) is reported.
# Exit 0 only when every case passes both.
#
# Blender: $BLENDER_BIN, else `blender` on PATH, else /snap/bin/blender.
# A snap Blender has its own /tmp: keep <out_dir> under $HOME.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
blend="${1:?scene.blend}"
out="${2:?out_dir}"
shift 2
blender="${BLENDER_BIN:-$(command -v blender || echo /snap/bin/blender)}"
mkdir -p "$out"
out="$(cd "$out" && pwd)"

"$blender" -b "$blend" --python-exit-code 1 --python "$here/proof.py" -- --out "$out" "$@" \
    > "$out/blender.log" 2>&1 || { grep -E '^\[|Error|Traceback' "$out/blender.log" | tail -40; exit 1; }
grep -E '^\[proof\]' "$out/blender.log"

cd "$repo"
fail=0
for case_dir in "$out"/shot*/; do
    name="$(basename "$case_dir")"
    uv run python scripts/shader_compare/compare.py "$case_dir/screenshot.png" "$case_dir/again.png" \
        --out "$case_dir/compare_again" > /dev/null
    uv run python scripts/shader_compare/compare.py "$case_dir/screenshot.png" "$case_dir/solved.png" \
        --out "$case_dir/compare_solved" > /dev/null
    read -r again_max solved_mean solved_over10 < <(uv run python - "$case_dir" <<'PY'
import json, sys
from pathlib import Path
d = Path(sys.argv[1])
a = json.loads((d / "compare_again/report.json").read_text())["pixels"]
s = json.loads((d / "compare_solved/report.json").read_text())["pixels"]
print(a["max_abs_diff_8bit"], round(s["mean_abs_diff_8bit"], 3), round(s["pct_pixels_over_10"], 2))
PY
)
    verdict=PASS
    if [ "$again_max" != "0.0" ]; then verdict=FAIL; fail=1; fi
    echo "[compare] $name: rendered twice max diff $again_max (must be 0) $verdict;" \
         "screenshot vs solved camera: mean diff $solved_mean/255, $solved_over10 % of pixels over 10/255"
done
if [ "$fail" = 0 ] && grep -q '^\[proof\] ALL PASS' "$out/blender.log"; then
    echo "PROOF PASS: $out/report.json"
else
    echo "PROOF FAIL: $out"
    exit 1
fi
