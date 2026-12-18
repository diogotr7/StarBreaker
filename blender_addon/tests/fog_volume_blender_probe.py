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

The ambient rows (WOR-2467) read the emission the same way: the Emission Color input times the
Emission Strength input, for two overlapping synthetic probes of uniform cubes and one Ambient
light, checked against ``fog_volume_utils`` (``fog_probe_weight``, ``blend_weights``,
``fog_ambient_light_gain``). The world rows check ``sync_world_scatter``.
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

import mathutils  # noqa: E402

from starbreaker_addon.runtime import env_probe_utils as epu  # noqa: E402
from starbreaker_addon.runtime import fog_volume_utils as fvu  # noqa: E402
from starbreaker_addon.runtime.constants import PROP_FOG_VOLUME_AMBIENT  # noqa: E402
from starbreaker_addon.runtime.importer.fog_volumes import _fog_material, sync_world_scatter  # noqa: E402

FOG_COLOUR = (0.5, 0.75, 1.0)
#: (centre, box size, uniform cube colour, probe colour, intensity), engine order.
PROBES = (((0.3, 0.0, 0.0), (2.0, 2.0, 2.0), (0.6, 0.2, 0.1), (1.0, 0.5, 2.0), 1.5),
          ((0.0, 0.0, 0.0), (3.0, 3.0, 3.0), (0.1, 0.4, 0.3), (2.0, 1.0, 1.0), 0.75))
LIGHT = {"name": "ambient", "position": (0.0, 0.0, 0.5), "radius": 1.5, "colour": (2.0, 1.0, 0.5)}

PARAMS = {"globalDensity": 5.0, "densityOffset": 100.0, "softEdges": 0.5, "densityNoiseOffset": 0.8}
RES = 8
SLICES = (0.0, 0.5)


def expected(shape: str, medium: dict, p: tuple[float, float, float]) -> float:
    scale = medium["noise_offset"] * medium["density"]
    return scale * max(fvu.soft_edge_weight(p, shape, medium["inv_soft_edge"]) - medium["offset"], 0.0)


def expected_ambient(shape: str, medium: dict, p: tuple[float, float, float]) -> np.ndarray:
    cubes = [(np.asarray(p) - centre) / (0.5 * np.asarray(size)) for centre, size, *_ in PROBES]
    weights = epu.blend_weights([fvu.fog_probe_weight(cube) for cube in cubes])
    light = sum(float(w) * np.asarray(cube) * np.asarray(colour) * intensity
                for w, (_, _, cube, colour, intensity) in zip(weights, PROBES))
    distance = float(np.linalg.norm(np.asarray(LIGHT["position"]) - p))
    light = light * fvu.fog_ambient_light_gain(LIGHT["colour"], LIGHT["radius"], distance)
    return light * np.asarray(FOG_COLOUR) * expected(shape, medium, p)


def _uniform_image(name: str, colour: tuple[float, float, float]) -> object:
    image = bpy.data.images.new(name, 4, 2, float_buffer=True)
    image.colorspace_settings.name = "Linear Rec.709"
    image.pixels.foreach_set([*colour, 1.0] * 8)
    return image


def _probes() -> list[dict]:
    rows = []
    for index, (centre, size, cube, colour, intensity) in enumerate(PROBES):
        world = mathutils.Matrix.Translation(centre)
        half = mathutils.Matrix.Diagonal((*(2.0 / value for value in size), 1.0))
        rows.append({"name": f"probe{index}", "to_box": [list(r) for r in half @ world.inverted()],
                     "to_cube": [list(r) for r in mathutils.Matrix.Identity(4)],
                     "image": _uniform_image(f"cube{index}", cube), "color": colour, "intensity": intensity})
    return rows


def render_slice(shape: str, medium: dict, y: float, ambient: bool = False) -> np.ndarray:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    mesh = bpy.data.meshes.new("slice")
    mesh.from_pydata([(-1, y, -1), (1, y, -1), (1, y, 1), (-1, y, 1)], [], [(0, 1, 2, 3)])
    if ambient:
        material = _fog_material("fog", shape, FOG_COLOUR, medium, _probes(), [LIGHT])
    else:
        material = _fog_material("fog", shape, (0.0, 0.0, 0.0), medium)
    tree = material.node_tree
    volume = next(node for node in tree.nodes if node.type == "PRINCIPLED_VOLUME")
    output = next(node for node in tree.nodes if node.type == "OUTPUT_MATERIAL")
    emission = tree.nodes.new("ShaderNodeEmission")
    emission.inputs["Color"].default_value = (1.0, 1.0, 1.0, 1.0)
    pairs = (("Emission Color", "Color"), ("Emission Strength", "Strength")) if ambient else (("Density", "Strength"),)
    for source, target in pairs:
        if volume.inputs[source].links:
            tree.links.new(volume.inputs[source].links[0].from_socket, emission.inputs[target])
        else:
            emission.inputs[target].default_value = volume.inputs[source].default_value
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
    path = Path(bpy.app.tempdir) / f"fog_{shape}_{y}_{int(ambient)}.exr"
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)
    pixels = np.array(bpy.data.images.load(str(path)).pixels[:], dtype=np.float32).reshape(RES, RES, 4)
    return pixels[..., :3] if ambient else pixels[..., 0]  # row 0 = bottom (z = -1)


def world_rows() -> list[dict]:
    """``sync_world_scatter``: hidden while a fog volume has the ambient term, given back after,
    and a world the user hid stays hidden."""
    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.world = bpy.data.worlds.new("world")
    fog = bpy.data.objects.new("fog", None)
    scene.collection.objects.link(fog)
    rows = [{"case": "no ambient fog", "got": sync_world_scatter(scene) or scene.world.cycles_visibility.scatter, "want": True}]
    fog[PROP_FOG_VOLUME_AMBIENT] = "{}"
    sync_world_scatter(scene)
    rows.append({"case": "ambient fog hides the world", "got": scene.world.cycles_visibility.scatter, "want": False})
    bpy.data.objects.remove(fog)
    sync_world_scatter(scene)
    rows.append({"case": "removed fog gives it back", "got": scene.world.cycles_visibility.scatter, "want": True})
    scene.world.cycles_visibility.scatter = False
    sync_world_scatter(scene)
    rows.append({"case": "a user-hidden world stays hidden", "got": scene.world.cycles_visibility.scatter, "want": False})
    return rows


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
    ambient_rows = []
    for shape in ("box", "ellipsoid"):
        image = render_slice(shape, medium, 0.25, ambient=True)
        for row in range(RES):
            for col in range(RES):
                p = (-1.0 + (col + 0.5) * 2.0 / RES, 0.25, -1.0 + (row + 0.5) * 2.0 / RES)
                ambient_rows.append({"case": f"{shape} ambient p=({p[0]:+.3f}, {p[2]:+.3f})",
                                     "got": [float(v) for v in image[row, col]],
                                     "want": [float(v) for v in expected_ambient(shape, medium, p)]})
    result.write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows, "ambient_rows": ambient_rows,
                                  "world_rows": world_rows()}, indent=1), encoding="utf-8")


main()
