"""The shader graph bench's ``prepare`` step keeps each face's material slot.

``prepare`` removes all materials before it saves the base file. If it also
deletes the face slot indices, every face uses slot 0 after Refresh Materials,
and the bench renders show slot 0 (a ship hull's damage layer) on all faces.

Runs ``strip_materials`` from ``shader_graph_bench.py`` in headless Blender
(skipped when Blender is not installed).
"""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path

TESTS_DIR = Path(__file__).resolve().parent
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))

SCRIPT = textwrap.dedent(
    """
    import importlib.util, json, sys
    import bpy

    spec = importlib.util.spec_from_file_location("shader_graph_bench", sys.argv[-2])
    bench = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bench)

    mesh = bpy.data.meshes.new("two_quads")
    mesh.from_pydata([(0, 0, 0), (1, 0, 0), (1, 1, 0), (0, 1, 0), (2, 0, 0), (2, 1, 0)], [],
                     [(0, 1, 2, 3), (1, 4, 5, 2)])
    obj = bpy.data.objects.new("two_quads", mesh)
    bpy.context.scene.collection.objects.link(obj)
    for name in ("damage", "paint"):
        mesh.materials.append(None)
        slot = obj.material_slots[-1]
        slot.link = "OBJECT"
        slot.material = bpy.data.materials.new(name)
    mesh.polygons[1].material_index = 1

    bench.strip_materials()

    with open(sys.argv[-1], "w") as out:
        json.dump({"indices": [p.material_index for p in mesh.polygons],
                   "materials": len(bpy.data.materials)}, out)
    """
)


@unittest.skipUnless(BLENDER.exists(), "needs Blender (BLENDER_BIN or the default install)")
class StripMaterialsKeepsSlotIndices(unittest.TestCase):
    def test_faces_keep_their_slot(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script, result = Path(tmp) / "probe.py", Path(tmp) / "result.json"
            script.write_text(SCRIPT)
            subprocess.run(
                [str(BLENDER), "-b", "--factory-startup", "--python", str(script), "--",
                 str(TESTS_DIR / "shader_graph_bench.py"), str(result)],
                check=True, capture_output=True,
            )
            data = json.loads(result.read_text())
        self.assertEqual(data["materials"], 0)
        self.assertEqual(data["indices"], [0, 1])


if __name__ == "__main__":
    unittest.main()
