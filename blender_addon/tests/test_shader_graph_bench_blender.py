"""The shader graph bench keeps each face's material slot and saves relative paths.

``prepare`` removes all materials before it saves the base file. If it also
deletes the face slot indices, every face uses slot 0 after Refresh Materials,
and the bench renders show slot 0 (a ship hull's damage layer) on all faces.

``save_sizes`` must write image paths and the package's scene path relative to the
saved file: the owner opens the bench files as another user, who cannot read the agent's
home folder (WOR-829: magenta textures).

Runs ``strip_materials`` and ``save_sizes`` from ``shader_graph_bench.py`` in headless Blender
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

SAVE_SCRIPT = textwrap.dedent(
    """
    import importlib.util, json, os, sys
    import bpy

    spec = importlib.util.spec_from_file_location("shader_graph_bench", sys.argv[-3])
    bench = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(bench)

    tmp = sys.argv[-2]
    texture = os.path.join(tmp, "textures", "paint.png")
    os.makedirs(os.path.dirname(texture))
    img = bpy.data.images.new("paint", 4, 4)
    img.filepath_raw = texture
    img.file_format = "PNG"
    img.save()
    bpy.data.images.remove(img)
    # ``bench`` works in an open file (the base file). Then Blender keeps an image loaded by
    # an absolute path absolute when it saves; with no open file it makes it relative.
    bpy.ops.wm.save_as_mainfile(filepath=os.path.join(tmp, "bench", "base.blend"))
    bpy.ops.wm.open_mainfile(filepath=os.path.join(tmp, "bench", "base.blend"))
    img = bpy.data.images.load(texture, check_existing=False)  # as the importer loads images
    img.name = "paint"
    img.use_fake_user = True
    root = bpy.data.objects.new("package_root", None)
    bpy.context.scene.collection.objects.link(root)
    root["starbreaker_scene_path"] = os.path.join(tmp, "Packages", "ship", "scene.json")
    root["starbreaker_export_root"] = tmp

    bench.save_sizes(bench.Path(tmp) / "bench" / "ship.blend")

    bpy.ops.wm.open_mainfile(filepath=os.path.join(tmp, "bench", "ship.blend"))
    img = bpy.data.images["paint"]
    root = bpy.data.objects["package_root"]
    with open(sys.argv[-1], "w") as out:
        json.dump({"image": img.filepath, "image_exists": os.path.exists(bpy.path.abspath(img.filepath)),
                   "scene_path": root["starbreaker_scene_path"],
                   "export_root": root["starbreaker_export_root"]}, out)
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


@unittest.skipUnless(BLENDER.exists(), "needs Blender (BLENDER_BIN or the default install)")
class SaveSizesWritesRelativePaths(unittest.TestCase):
    def test_paths_are_relative_to_the_saved_file(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            (Path(tmp) / "bench").mkdir()
            script, result = Path(tmp) / "probe.py", Path(tmp) / "result.json"
            script.write_text(SAVE_SCRIPT)
            subprocess.run(
                [str(BLENDER), "-b", "--factory-startup", "--python", str(script), "--",
                 str(TESTS_DIR / "shader_graph_bench.py"), tmp, str(result)],
                check=True, capture_output=True,
            )
            data = json.loads(result.read_text())
        self.assertEqual(data["image"], "//../textures/paint.png")
        self.assertTrue(data["image_exists"])
        self.assertEqual(Path(data["scene_path"]), Path("../Packages/ship/scene.json"))
        self.assertEqual(Path(data["export_root"]), Path(".."))


if __name__ == "__main__":
    unittest.main()
