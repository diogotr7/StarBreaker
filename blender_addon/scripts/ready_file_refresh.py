"""Blender side of ``ready_file_test_set.py``: finish one exported scene with this add-on and save it.

    blender -b --factory-startup --python-exit-code 1 \
        --python ready_file_refresh.py -- <scene.blend> <out.blend>

The lighting mode is Game match: only there does the add-on link the lamps to their rooms.
"""

from pathlib import Path
import sys

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime import package_ops  # noqa: E402
from starbreaker_addon.runtime.constants import LIGHTING_MODE_GAME_MATCH, PROP_PACKAGE_ROOT  # noqa: E402

source, target = sys.argv[sys.argv.index("--") + 1:]
bpy.ops.wm.open_mainfile(filepath=source)
starbreaker_addon.register()
bpy.context.scene.starbreaker_lighting_mode = LIGHTING_MODE_GAME_MATCH
roots = [obj for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT)]
if not roots:
    raise RuntimeError(f"no package root in {source}")
for root in roots:
    package_ops.refresh_materials_for_package_root(bpy.context, root, only_unloaded=True)
bpy.ops.wm.save_as_mainfile(filepath=target, copy=True)
