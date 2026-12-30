"""Count, for each shader family, how the exporter made the materials of a package.

Run in headless Blender (``scripts/shader_import_probe.sh`` does it):

    blender -b --factory-startup --python-exit-code 1 \
        --python material_source_blender_probe.py -- <scene.blend> [family ...]

Opens the package and prints one ``PROBE`` JSON line: for each family the number
of used materials that the exporter made as ``translated``, ``missing_data`` or ``hand_port``, the names of the
hand-port ones, and the package's translation report (missing-data causes,
hand-port reasons). With family names, only those families are counted.
This is the "one ship import" proof of a retirement task.
"""
from __future__ import annotations

import json
from collections import Counter, defaultdict
from pathlib import Path
import sys

import bpy

ADDON = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ADDON))

argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
if not argv:
    raise SystemExit("usage: ... -- <scene.blend> [family ...]")
blend, wanted = argv[0], set(argv[1:])

# The add-on must be registered after the file opens: opening a file drops it.
bpy.ops.wm.open_mainfile(filepath=blend)
import starbreaker_addon  # noqa: E402

starbreaker_addon.register()
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_MATERIAL_SOURCE, PROP_PACKAGE_ROOT, PROP_SHADER_FAMILY, PROP_TRANSLATION_REPORT,
)

roots = [o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT)]

families: dict[str, Counter] = defaultdict(Counter)
hand_port: dict[str, list[str]] = defaultdict(list)
for material in bpy.data.materials:
    family = material.get(PROP_SHADER_FAMILY)
    if not family or not material.users or (wanted and family not in wanted):
        continue
    source = material.get(PROP_MATERIAL_SOURCE) or "unbuilt"
    families[family][source] += 1
    if source == "hand_port":
        hand_port[family].append(material.name)

reports = []
for root in roots:
    raw = root.get(PROP_TRANSLATION_REPORT)
    if raw:
        report = json.loads(raw)
        reports.append({
            "root": root.name,
            "translated": report.get("translated"),
            "missing_data": report.get("missing_data"),
            "hand_port_reasons": dict(Counter(f.get("reason") for f in report.get("fallbacks", []))),
        })

print("PROBE " + json.dumps({
    "roots": len(roots),
    "families": {f: dict(c) for f, c in sorted(families.items())},
    "hand_port": {f: sorted(n)[:20] for f, n in sorted(hand_port.items())},
    "reports": reports,
}, sort_keys=True))
