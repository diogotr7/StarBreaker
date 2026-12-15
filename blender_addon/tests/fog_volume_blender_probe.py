"""Run in Blender: a fog volume's density is the engine's density function (WOR-1957).

``blender -b --factory-startup --python fog_volume_blender_probe.py -- <result.json>``

Builds the fog material of each shape (``importer/fog_volumes._fog_material``) and wires its
Density input to an Emission surface on a slice of the volume's object space (the plane
``y = const``, ``x, z`` in ``[-1, 1]``). An orthographic camera reads one ray per pixel centre,
so each pixel is the node graph's density there, checked against ``fog_volume_utils``:
``noise · 0.1·globalDensity · max(soft_edge_weight − 0.001·densityOffset, 0)``.

The density field, not a transmittance render: Cycles' estimator for a heterogeneous volume
reads darker than ``exp(−∫ density)`` on a silhouette pixel (measured here, WOR-1957), which
would test Cycles, not the add-on. Values are synthetic (arbitrary, not game data).
``test_fog_volume_blender.py`` runs it.
"""

from __future__ import annotations

import json
import math
import sys
from pathlib import Path

import bpy
import numpy as np

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent), str(TESTS)]

from starbreaker_addon.runtime import fog_volume_utils as fvu  # noqa: E402
from starbreaker_addon.runtime.importer.fog_volumes import _fog_material  # noqa: E402

PARAMS = {"globalDensity": 5.0, "densityOffset": 100.0, "softEdges": 0.5, "densityNoiseOffset": 0.8}
RES = 8
SLICES = (0.0, 0.5)


def expected(shape: str, medium: dict, p: tuple[float, float, float]) -> float:
    scale = medium["noise_offset"] * medium["density"]
    return scale * max(fvu.soft_edge_weight(p, shape, medium["inv_soft_edge"]) - medium["offset"], 0.0)


def render_slice(shape: str, medium: dict, y: float) -> np.ndarray:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    mesh = bpy.data.meshes.new("slice")
    mesh.from_pydata([(-1, y, -1), (1, y, -1), (1, y, 1), (-1, y, 1)], [], [(0, 1, 2, 3)])
    material = _fog_material("fog", shape, (0.0, 0.0, 0.0), medium)
    tree = material.node_tree
    volume = next(node for node in tree.nodes if node.type == "PRINCIPLED_VOLUME")
    output = next(node for node in tree.nodes if node.type == "OUTPUT_MATERIAL")
    emission = tree.nodes.new("ShaderNodeEmission")
    emission.inputs["Color"].default_value = (1.0, 1.0, 1.0, 1.0)
    if volume.inputs["Density"].links:
        tree.links.new(volume.inputs["Density"].links[0].from_socket, emission.inputs["Strength"])
    else:
        emission.inputs["Strength"].default_value = volume.inputs["Density"].default_value
    tree.links.new(emission.outputs[0], output.inputs["Surface"])
    tree.links.remove(output.inputs["Volume"].links[0])
    mesh.materials.append(material)
    scene.collection.objects.link(bpy.data.objects.new("slice", mesh))
    camera = bpy.data.objects.new("cam", bpy.data.cameras.new("cam"))
    camera.data.type = "ORTHO"
    camera.data.ortho_scale = 2.0
    camera.location = (0.0, -5.0, 0.0)
    camera.rotation_euler = (math.radians(90), 0.0, 0.0)  # looks along +y; image x = +x, up = +z
    scene.collection.objects.link(camera)
    scene.camera = camera
    scene.render.engine = "CYCLES"
    scene.cycles.device = "CPU"
    scene.cycles.samples = 1
    scene.cycles.use_denoising = False
    scene.cycles.filter_width = 0.01  # one ray at the pixel centre
    scene.render.resolution_x = scene.render.resolution_y = RES
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "OPEN_EXR"
    path = Path(bpy.app.tempdir) / f"fog_{shape}_{y}.exr"
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    pixels = np.array(bpy.data.images.load(str(path)).pixels[:], dtype=np.float32).reshape(RES, RES, 4)
    return pixels[..., 0]  # row 0 = bottom (z = -1)


def main() -> None:
    result = Path(sys.argv[sys.argv.index("--") + 1])
    medium = fvu.fog_medium(PARAMS)
    rows = []
    for shape in ("box", "ellipsoid"):
        for y in SLICES:
            image = render_slice(shape, medium, y)
            for row in range(RES):
                for col in range(RES):
                    p = (-1.0 + (col + 0.5) * 2.0 / RES, y, -1.0 + (row + 0.5) * 2.0 / RES)
                    rows.append({"case": f"{shape} p=({p[0]:+.3f}, {p[1]:+.3f}, {p[2]:+.3f})",
                                 "got": float(image[row, col]), "want": expected(shape, medium, p)})
    result.write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows}, indent=1), encoding="utf-8")


main()
