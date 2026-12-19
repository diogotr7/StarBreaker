"""Run in Blender: the Cycles light window (WOR-1361), rendered.

``blender -b --factory-startup --python light_window_blender_probe.py -- <result.json> [scene.blend] [--big-bulb]``

Without ``scene.blend`` the add-on builds the window (``light_power.window_factor``,
``wire_light_strength``) on a new point light. With it, the probe takes the first
lamp of that file that has a node tree: the exporter's ``scene.blend`` lamp (write
one with the Rust test ``scene_blend_lamp_writes_the_window_into_the_emission_strength``
and ``SB_LIGHT_WINDOW_PROBE_BLEND=<path>``); its gobo image node is removed and it
is made a point light, so only the window is measured. The lamp's own soft-falloff
setting is kept: it is part of what is measured.

A white diffuse plane faces the light; a camera 1 cm above it renders 8 x 8 pixels
in Cycles with no bounces. Each row is the pixel value less a render with the light
off, over Blender's far field ``P / (4 pi^2 d^2)``, next to the rule over the same
far field (rule section 2, "Cycles window").

Default: a small bulb (``rb`` 0.2 m, ``t`` 1, ``R`` 8 m) at ``d = 0.5 R`` (full
light), ``0.9 R`` (in the fade band) and ``1.05 R`` (past the cut-off); the rule is
``saturate((1 - d/R) / f)^2`` there. ``--big-bulb``: the hangar wall-fill shape of
WOR-1539 (``rb`` 10 m, ``t`` 0.3, ``R`` 80 m; exporter lamp from the Rust test
``scene_blend_big_bulb_lamp_for_the_cycles_probe`` and
``SB_LIGHT_WINDOW_BIG_BULB_PROBE_BLEND=<path>``) at ``d = 1.2 rb`` to ``6 rb``, each
row within 1% (rule section 2, "Large bulbs", WOR-1611). All values are synthetic.
"""

from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path

import bpy

ADDON = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON / "starbreaker_addon" / "runtime" / "importer"))
import light_power  # noqa: E402  (bpy-free module)

args = sys.argv[sys.argv.index("--") + 1:]
big_bulb = "--big-bulb" in args
args = [arg for arg in args if arg != "--big-bulb"]
result_path = Path(args[0])
#: (rb, t, R) of the probed lamp, and the distances with their tolerance.
window = (10.0, 0.3, 80.0) if big_bulb else (0.2, 1.0, 8.0)
if big_bulb:
    distances, tolerance = [window[0] * k for k in (1.2, 1.5, 2.0, 3.0, 4.5, 6.0)], 0.01
else:
    distances, tolerance = [window[2] * k for k in (0.5, 0.9, 1.05)], 0.02
if len(args) > 1:
    bpy.ops.wm.open_mainfile(filepath=args[1])
    light = next(data for data in bpy.data.lights if data.node_tree is not None)
    for node in [n for n in light.node_tree.nodes if n.bl_idname == "ShaderNodeTexImage"]:
        light.node_tree.nodes.remove(node)
    light.type = "POINT"
    source = "scene.blend"
else:
    light = bpy.data.lights.new("window", "POINT")
    light.shadow_soft_size, light.cutoff_distance, light.energy = window[0], window[2], 1.0
    light_power.wire_light_strength(light, [light_power.window_factor(light, window)])
    source = "add-on"
assert math.isclose(light.shadow_soft_size, window[0], rel_tol=1e-6) and math.isclose(
    light.cutoff_distance, window[2], rel_tol=1e-6), "the lamp is not the probed window"

scene = bpy.context.scene
for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
lamp = bpy.data.objects.new("probe_light", light)
scene.collection.objects.link(lamp)
scene.world = bpy.data.worlds.new("black")
scene.world.use_nodes = True
scene.world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.0
material = bpy.data.materials.new("white")
material.use_nodes = True
bsdf = material.node_tree.nodes["Principled BSDF"]
bsdf.inputs["Base Color"].default_value = (1.0, 1.0, 1.0, 1.0)
bsdf.inputs["Roughness"].default_value = 1.0
bsdf.inputs["Specular IOR Level"].default_value = 0.0
bpy.ops.mesh.primitive_plane_add(size=0.2)
plane = bpy.context.object
plane.data.materials.append(material)
camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
camera.data.type, camera.data.ortho_scale, camera.data.clip_start = "ORTHO", 0.05, 0.001
scene.collection.objects.link(camera)
scene.camera = camera
scene.render.engine = "CYCLES"
scene.cycles.device, scene.cycles.samples, scene.cycles.max_bounces = "CPU", 256, 0
scene.cycles.use_denoising = False  # measured pixel values, not a picture: the render rule's data exception
scene.render.resolution_x = scene.render.resolution_y = 8
scene.view_settings.view_transform = "Standard"
scene.render.image_settings.file_format = "OPEN_EXR"
work = Path(tempfile.mkdtemp(dir=result_path.parent))


def render(d: float) -> float:
    plane.location = (0.0, 0.0, -d)
    camera.location = (0.0, 0.0, -d + 0.01)
    scene.render.filepath = str(work / f"d{d:.3f}_{light.energy:g}.exr")
    bpy.ops.render.render(write_still=True)
    pixels = list(bpy.data.images.load(scene.render.filepath, check_existing=False).pixels)
    return sum(pixels[0::4]) / (len(pixels) // 4)


energy = light.energy
rows = []
for d in distances:
    light.energy = energy
    lit = render(d)
    light.energy = 0.0
    dark = render(d)
    far_field = energy / (4.0 * math.pi ** 2 * d * d)
    rows.append({"d": d, "got": (lit - dark) / far_field, "want": light_power.window_strength(window, d),
                 "tolerance": tolerance * light_power.window_strength(window, d) if big_bulb else tolerance})
report = {"blender": bpy.app.version_string, "source": source, "soft_falloff": light.use_soft_falloff, "rows": rows}
result_path.write_text(json.dumps(report, indent=1))
