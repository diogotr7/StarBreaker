"""``scripts/fleet_compare_blender.py`` (WOR-4017) saves without the paint table and leaves the session as it was.

Runs headless Blender (skipped when it is not installed; ``BLENDER_BIN`` names the program).
"""

from __future__ import annotations

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent.parent / "scripts"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
PROBE = f"""
import sys, bpy
from pathlib import Path
sys.path.insert(0, {str(SCRIPTS)!r})
from fleet_compare_blender import save
hull, other = bpy.data.objects["Cube"], bpy.data.meshes.new("other")
other["note"] = 1
material = hull.data.materials[0]
hull["starbreaker_paint_mesh_0"] = other
spare = bpy.data.materials.new("spare")
text = bpy.data.texts.new("SB Paint Materials")
text.use_fake_user = False
text["1"], text["2"] = material, spare
hull["starbreaker_paint_registry"] = text
hull["starbreaker_paint_slots_1"] = [1, 0]
material["starbreaker_ready"] = 1
target = Path(sys.argv[-1])
save(target, hull)
assert hull["starbreaker_paint_mesh_0"] == other, hull["starbreaker_paint_mesh_0"]
assert hull["starbreaker_paint_registry"] == text and text["1"] == material and text["2"] == spare
assert [type(n) for n in hull["starbreaker_paint_slots_1"]] == [int, int]
assert material["starbreaker_ready"] == 1
bpy.ops.wm.open_mainfile(filepath=str(target))
assert not [name for name in bpy.data.objects["Cube"].keys() if name.startswith("starbreaker_")]
bpy.data.orphans_purge(do_recursive=True)
assert "spare" not in bpy.data.materials, "the material of another paint has no user in the saved state"
"""


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class FleetCompareBlenderTests(unittest.TestCase):
    def test_a_save_leaves_the_paint_table_of_the_session(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as folder:
            run = subprocess.run([BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python-expr", PROBE,
                                  "--", str(Path(folder) / "saved.blend")], capture_output=True, text=True, timeout=300)
        self.assertEqual(run.returncode, 0, run.stdout[-2000:] + run.stderr[-2000:])


if __name__ == "__main__":
    unittest.main()
