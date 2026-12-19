"""Run in Blender: the projector gobo looked up from the light's centre (WOR-1570), rendered.

``blender -b --factory-startup --python light_gobo_blender_probe.py -- <result.json> [scene.blend]``

Without ``scene.blend`` the add-on builds the lookup (``light_power.build_gobo_uv``)
into a new spot light's tree. With it, the probe takes the first spot lamp of that
file that has an Image Texture in its tree: the exporter's ``scene.blend`` lamp (write
one with the Rust test ``scene_blend_lamp_writes_the_window_into_the_emission_strength``
and ``SB_LIGHT_WINDOW_PROBE_BLEND=<path>``).

The gobo image is replaced by a generated pattern whose pixel is ``(f(u), f(v), 1)``,
``f(t) = 0.5 + 0.5 sin(12 pi t)``: red / blue and green / blue read ``f`` of the
coordinate the light sampled, whatever the strength. A lookup from the sampled
point on the bulb (Cycles' own spot UV) averages ``f`` over the bulb and flattens
it; a linear ramp would not tell the two apart. The lamp has a 0.2 m bulb (the
case Cycles' own spot UV blurs), is turned and sits under a turned parent. A white
diffuse plane faces the light at points of the lamp's frame inside the cone (the exporter test lamp's is 60 degrees); a camera
1 cm above it renders 8 x 8 pixels in Cycles with no bounces. Each row is the read
coordinate next to ``f`` of ``light_power.gobo_uv`` of the point. All values are synthetic.
"""

from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path

import bpy
from mathutils import Euler, Vector

ADDON = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON / "starbreaker_addon" / "runtime" / "importer"))
import light_power  # noqa: E402  (bpy-free module)

args = sys.argv[sys.argv.index("--") + 1:]
result_path = Path(args[0])
SIZE = 512
PERIODS = 6


def pattern(t: float) -> float:
    return 0.5 + 0.5 * math.sin(2.0 * math.pi * PERIODS * t)


if len(args) > 1:
    bpy.ops.wm.open_mainfile(filepath=args[1])
    light = next(
        data for data in bpy.data.lights
        if data.type == "SPOT" and data.node_tree is not None
        and any(n.bl_idname == "ShaderNodeTexImage" for n in data.node_tree.nodes)
    )
    source = "scene.blend"
else:
    light = bpy.data.lights.new("gobo", "SPOT")
    light.spot_size = math.radians(95.0)
    light.use_nodes = True
    tree = light.node_tree
    tree.nodes.clear()
    emission = tree.nodes.new("ShaderNodeEmission")
    tree.links.new(emission.outputs["Emission"], tree.nodes.new("ShaderNodeOutputLight").inputs["Surface"])
    image_node = tree.nodes.new("ShaderNodeTexImage")
    tree.links.new(image_node.outputs["Color"], emission.inputs["Color"])
    tree.links.new(light_power.build_gobo_uv(tree, light.spot_size), image_node.inputs["Vector"])
    source = "add-on"
light.shadow_soft_size, light.spot_blend, light.energy = 0.2, 0.0, 10.0

ramp = bpy.data.images.new("uv_pattern", SIZE, SIZE, float_buffer=True)
ramp.colorspace_settings.name = "Non-Color"
ramp.pixels.foreach_set([
    value
    for y in range(SIZE)
    for x in range(SIZE)
    for value in (pattern((x + 0.5) / SIZE), pattern((y + 0.5) / SIZE), 1.0, 1.0)
])
ramp.pack()
for node in light.node_tree.nodes:
    if node.bl_idname == "ShaderNodeTexImage":
        node.image, node.interpolation, node.extension = ramp, "Linear", "EXTEND"

scene = bpy.context.scene
for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene.world = bpy.data.worlds.new("black")
scene.world.use_nodes = True
scene.world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.0
material = bpy.data.materials.new("white")
material.use_nodes = True
bsdf = material.node_tree.nodes["Principled BSDF"]
bsdf.inputs["Base Color"].default_value = (1.0, 1.0, 1.0, 1.0)
bsdf.inputs["Roughness"].default_value = 1.0
bsdf.inputs["Specular IOR Level"].default_value = 0.0
bpy.ops.mesh.primitive_plane_add(size=0.02)
plane = bpy.context.object
plane.data.materials.append(material)
plane.rotation_mode = "QUATERNION"
camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
camera.data.type, camera.data.ortho_scale, camera.data.clip_start = "ORTHO", 0.005, 0.001
camera.rotation_mode = "QUATERNION"
scene.collection.objects.link(camera)
scene.camera = camera
scene.render.engine = "CYCLES"
scene.cycles.device, scene.cycles.samples, scene.cycles.max_bounces = "CPU", 256, 0
scene.cycles.use_denoising = False  # measured pixel values, not a picture: the render rule's data exception
scene.render.resolution_x = scene.render.resolution_y = 8
scene.view_settings.view_transform = "Standard"
scene.render.image_settings.file_format = "OPEN_EXR"
work = Path(tempfile.mkdtemp(dir=result_path.parent))

parent = bpy.data.objects.new("parent", None)
parent.location, parent.rotation_euler = (3.0, -2.0, 1.0), Euler((0.3, -0.5, 1.1))
scene.collection.objects.link(parent)
lamp = bpy.data.objects.new("gobo_lamp", light)
lamp.parent = parent
lamp.location, lamp.rotation_euler = (0.5, 1.0, -0.25), Euler((0.7, 0.2, -0.9))
scene.collection.objects.link(lamp)
bpy.context.view_layer.update()
lamp_world = lamp.matrix_world.translation.copy()

rows = []
for index, p in enumerate(((0.0, 0.0, -1.0), (0.3, 0.0, -1.0), (0.0, -0.35, -1.2), (0.25, 0.2, -0.9), (-0.35, 0.1, -1.1))):
    world = lamp.matrix_world @ Vector(p)
    normal = (lamp_world - world).normalized()
    turn = normal.to_track_quat("Z", "Y")
    plane.location, plane.rotation_quaternion = world, turn
    camera.location, camera.rotation_quaternion = world + normal * 0.01, turn
    scene.render.filepath = str(work / f"p{index}.exr")
    bpy.ops.render.render(write_still=True)
    pixels = list(bpy.data.images.load(scene.render.filepath, check_existing=False).pixels)
    red, green, blue = (sum(pixels[c::4]) for c in range(3))
    want = light_power.gobo_uv(p, light.spot_size)
    rows.append({"case": f"f(u) {p}", "got": red / blue, "want": pattern(want[0])})
    rows.append({"case": f"f(v) {p}", "got": green / blue, "want": pattern(want[1])})
result_path.write_text(json.dumps({"blender": bpy.app.version_string, "source": source, "rows": rows}, indent=1))
