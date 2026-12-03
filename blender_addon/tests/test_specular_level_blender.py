"""Hand-port groups give Blender's Principled BSDF the game's reflectance (F0).

The material specular value of a layer is the reflectance at normal incidence
(F0, e.g. 0.044 for paint). Blender's Principled BSDF does not take F0: its
dielectric F0 is ``((IOR - 1) / (IOR + 1))^2 * 2 * Specular IOR Level``.

Runs the add-on's real ``HardSurface`` and ``Illum`` runtime groups in headless
Blender (skipped when Blender is not installed). For each group a copy gets an
extra output with the value linked into "Specular IOR Level"; a tiny Cycles
render of that value as emission (Standard view, EXR) reads it back. The test
then computes Blender's F0 from it and the BSDF's IOR.
"""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))

# Synthetic reflectances in the range of dielectric paints and plastics.
F0_VALUES = [0.02, 0.044, 0.06]

# (probe name, group builder expression)
PROBES = [
    ("hard_surface", "importer._ensure_runtime_hard_surface_group()"),
    ("illum", "importer._ensure_runtime_illum_group()"),
]

SCRIPT = """
import bpy, json, sys, traceback
sys.path.insert(0, {addon!r})
from starbreaker_addon.runtime.importer import PackageImporter
bpy.ops.wm.read_factory_settings(use_empty=True)
importer = object.__new__(PackageImporter)
importer.bundled_template_contract = None
scene = bpy.context.scene
scene.render.engine = "CYCLES"
scene.cycles.samples = 1
scene.cycles.use_denoising = False  # the denoiser changes a flat 4x4 image
scene.render.resolution_x = scene.render.resolution_y = 4
scene.view_settings.view_transform = "Standard"
scene.render.image_settings.file_format = "OPEN_EXR"
bpy.ops.mesh.primitive_plane_add(size=20)  # fills the view: no background in a pixel
plane = bpy.context.object
cam = bpy.data.objects.new("cam", bpy.data.cameras.new("cam"))
scene.collection.objects.link(cam)
cam.location = (0, 0, 3)
scene.camera = cam

def render():
    path = bpy.app.tempdir + "specular.exr"
    scene.render.filepath = path
    bpy.ops.render.render(write_still=True)
    img = bpy.data.images.load(path)
    value = img.pixels[0]
    bpy.data.images.remove(img)
    return value

def probe(tree, f0):
    copy = tree.copy()
    bsdfs = [n for n in copy.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled"]
    assert len(bsdfs) == 1, [n.name for n in bsdfs]
    bsdf = bsdfs[0]
    level = bsdf.inputs["Specular IOR Level"]
    assert level.is_linked, "Specular IOR Level is not linked"
    ior = bsdf.inputs["IOR"]
    assert not ior.is_linked, "IOR is linked"
    copy.interface.new_socket(name="SB Probe", in_out="OUTPUT", socket_type="NodeSocketFloat")
    out = next(n for n in copy.nodes if n.bl_idname == "NodeGroupOutput")
    copy.links.new(level.links[0].from_socket, out.inputs["SB Probe"])
    mat = bpy.data.materials.new("m")
    mat.use_nodes = True
    nt = mat.node_tree
    nt.nodes.clear()
    e = nt.nodes.new("ShaderNodeEmission")
    o = nt.nodes.new("ShaderNodeOutputMaterial")
    nt.links.new(e.outputs[0], o.inputs[0])
    g = nt.nodes.new("ShaderNodeGroup")
    g.node_tree = copy
    g.inputs["Primary Specular"].default_value = f0
    g.inputs["Secondary Specular"].default_value = f0
    nt.links.new(g.outputs["SB Probe"], e.inputs["Color"])
    plane.data.materials.clear()
    plane.data.materials.append(mat)
    return [render(), ior.default_value]

result = {{}}
for name, expr in {probes!r}:
    try:
        tree = eval(expr)
        result[name] = [[f0, *probe(tree, f0)] for f0 in {f0s!r}]
    except Exception:
        result[name] = traceback.format_exc()
print("SB_RESULT", json.dumps(result))
"""


def blender_f0(level: float, ior: float) -> float:
    """Dielectric F0 of Blender's Principled BSDF (Blender 4.0+)."""
    return ((ior - 1.0) / (ior + 1.0)) ** 2 * 2.0 * level


@unittest.skipUnless(BLENDER.exists(), "needs Blender 5.1 (BLENDER_BIN or the default install)")
class SpecularLevelBlenderTests(unittest.TestCase):
    result: dict

    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            script = Path(tmp) / "specular_level.py"
            script.write_text(SCRIPT.format(addon=str(ADDON_ROOT), probes=PROBES, f0s=F0_VALUES), encoding="utf-8")
            run = subprocess.run(
                [str(BLENDER), "-b", "--factory-startup", "--python", str(script)],
                capture_output=True, text=True, timeout=300,
            )
        line = next((l for l in run.stdout.splitlines() if l.startswith("SB_RESULT")), None)
        if line is None:
            raise AssertionError(f"Blender gave no result:\n{run.stdout[-3000:]}\n{run.stderr[-3000:]}")
        cls.result = json.loads(line[len("SB_RESULT "):])

    def _check(self, name: str) -> None:
        rows = self.result[name]
        self.assertIsInstance(rows, list, rows)
        for f0, level, ior in rows:
            with self.subTest(f0=f0):
                self.assertAlmostEqual(blender_f0(level, ior), f0, places=4)

    def test_hard_surface_gives_the_game_reflectance(self) -> None:
        self._check("hard_surface")

    def test_illum_gives_the_game_reflectance(self) -> None:
        self._check("illum")


if __name__ == "__main__":
    unittest.main()
