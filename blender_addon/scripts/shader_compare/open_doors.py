"""Interior variant of a ship compare scene: every door open (WOR-1586).

The interior game shots (Clipper 6 / 7, Hyun 6) are taken with the ship's doors
open. This snaps every ``<owner>__door_open`` clip of the ship package to its
last frame (``build_hangar_rig.set_open_pose``, the same rule as the rig's floor)
and saves the scene under a new name. The ship's own pose (``--pose`` of
``build_ship_scene.py``) and its placement are kept.

    blender -b --factory-startup <ship>_compare.blend \
      --python blender_addon/scripts/shader_compare/open_doors.py -- <ship>_interior.blend

Prints ``SC_OPEN_DOORS {...}`` with the clips it snapped.
"""

import json
import sys
from pathlib import Path

import bpy

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))

from build_hangar_rig import register_addon, set_open_pose  # noqa: E402


def main() -> None:
    argv = sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else []
    if len(argv) != 1:
        raise SystemExit("usage: open_doors.py -- <out.blend>")
    out = Path(argv[0]).resolve()
    package_ops, root = register_addon()
    clips = set_open_pose(package_ops, root, "snap_last")
    bpy.ops.wm.save_as_mainfile(filepath=str(out), relative_remap=True)
    print("SC_OPEN_DOORS " + json.dumps({"root": root.name, "clips": clips, "output": str(out)}))


if __name__ == "__main__":
    main()
