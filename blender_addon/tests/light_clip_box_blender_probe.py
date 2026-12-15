"""Run in Blender: the light clip box and the Planar window (WOR-1533), rendered.

``blender -b --factory-startup --python light_clip_box_blender_probe.py -- <result.json>``

Clip box: a point light with only the box in its tree (``light_power.build_clip_box``),
under a turned parent and turned by a synthetic light rotation times the lamp basis
correction, the way ``create_light`` places it. A white diffuse plane faces the light
at points of the light's frame inside the box, outside it and in a face's fade band.
Planar: an area light with only ``build_planar_window`` at ``d = 0.5 R``, ``0.9 R``,
``1.05 R``. Each row is the pixel value over the same render with a plain Emission
(strength 1), next to the reference (``clip_box_factor``, the forced fade squared).
A camera 1 cm above the plane renders 8 x 8 pixels in Cycles with no bounces. All
values are synthetic.
"""

from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path

import bpy
from mathutils import Euler, Matrix, Quaternion, Vector

ADDON = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON / "starbreaker_addon" / "runtime" / "importer"))
import light_power  # noqa: E402  (bpy-free module)

result_path = Path(sys.argv[sys.argv.index("--") + 1:][0])
#: ``GLTF_LIGHT_BASIS_CORRECTION`` (``runtime/constants.py``).
BASIS_CORRECTION = Quaternion((math.sqrt(0.5), 0.0, -math.sqrt(0.5), 0.0))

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
bpy.ops.mesh.primitive_plane_add(size=0.2)
plane = bpy.context.object
plane.data.materials.append(material)
plane.rotation_mode = camera_mode = "QUATERNION"
camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
camera.data.type, camera.data.ortho_scale, camera.data.clip_start = "ORTHO", 0.05, 0.001
camera.rotation_mode = camera_mode
scene.collection.objects.link(camera)
scene.camera = camera
scene.render.engine = "CYCLES"
scene.cycles.device, scene.cycles.samples, scene.cycles.max_bounces = "CPU", 128, 0
scene.cycles.use_denoising = False  # measured pixel values, not a picture: the render rule's data exception
scene.render.resolution_x = scene.render.resolution_y = 8
scene.view_settings.view_transform = "Standard"
scene.render.image_settings.file_format = "OPEN_EXR"
work = Path(tempfile.mkdtemp(dir=result_path.parent))
counter = iter(range(10_000))


def plain(light) -> None:
    light.use_nodes = True
    tree = light.node_tree
    tree.nodes.clear()
    emission = tree.nodes.new("ShaderNodeEmission")
    tree.links.new(emission.outputs["Emission"], tree.nodes.new("ShaderNodeOutputLight").inputs["Surface"])


def render_at(point: Vector, lamp_world: Vector) -> float:
    """Mean red of the plane at ``point`` turned to face ``lamp_world``."""
    normal = (lamp_world - point).normalized()
    turn = normal.to_track_quat("Z", "Y")
    plane.location, plane.rotation_quaternion = point, turn
    camera.location, camera.rotation_quaternion = point + normal * 0.01, turn
    scene.render.filepath = str(work / f"r{next(counter)}.exr")
    bpy.ops.render.render(write_still=True)
    pixels = list(bpy.data.images.load(scene.render.filepath, check_existing=False).pixels)
    return sum(pixels[0::4]) / (len(pixels) // 4)


def ratio(light, build, point: Vector, lamp_world: Vector) -> float:
    plain(light)
    reference = render_at(point, lamp_world)
    light_power.wire_light_strength(light, [build])
    return render_at(point, lamp_world) / reference


rows = []

# --- clip box -----------------------------------------------------------------
box_record = {"origin": [-1.0, -1.0, -1.0], "axes": [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]],
              "fade_min": [0.1, 0.1, 0.2], "fade_max": [0.9, 0.9, 0.5]}
parent = bpy.data.objects.new("parent", None)
parent.location, parent.rotation_euler = (3.0, -2.0, 1.0), Euler((0.3, -0.5, 1.1))
scene.collection.objects.link(parent)
point_light = bpy.data.lights.new("box", "POINT")
point_light.shadow_soft_size, point_light.energy = 0.01, 10.0
lamp = bpy.data.objects.new("box_lamp", point_light)
lamp.parent = parent
light_rotation = Euler((0.7, 0.2, -0.9)).to_quaternion()  # the light's scene rotation, Blender axes
lamp.location, lamp.rotation_mode = (0.5, 1.0, -0.25), "QUATERNION"
lamp.rotation_quaternion = light_rotation @ BASIS_CORRECTION
scene.collection.objects.link(lamp)
bpy.context.view_layer.update()
lamp_from_light = lamp.rotation_quaternion.inverted() @ light_rotation
box = light_power.lamp_clip_box(box_record, [tuple(row) for row in lamp_from_light.to_matrix()])
lamp_world = lamp.matrix_world.translation.copy()
for p in ((0.0, 0.0, -0.5), (1.5, 0.0, -0.5), (0.0, -1.2, 0.3), (0.0, 0.0, 0.5), (-0.95, 0.3, -0.5)):
    blender_axes = Vector((p[0], -p[2], p[1]))
    local = Vector(lamp.location) + light_rotation @ blender_axes
    world = parent.matrix_world @ local
    in_lamp = lamp.matrix_world.inverted() @ world
    rows.append({"case": f"box {p}", "want": light_power.clip_box_factor(box, tuple(in_lamp)),
                 "got": ratio(point_light, lambda tree: light_power.build_clip_box(tree, box), world, lamp_world)})
bpy.data.objects.remove(lamp)

# --- Planar window --------------------------------------------------------------
radius = 8.0
area = bpy.data.lights.new("planar", "AREA")
area.shape, area.size, area.size_y, area.energy = "RECTANGLE", 0.05, 0.05, 10.0
area_lamp = bpy.data.objects.new("planar_lamp", area)
scene.collection.objects.link(area_lamp)
bpy.context.view_layer.update()
for fraction in (0.5, 0.9, 1.05):
    want = min(max((1.0 - fraction) / light_power.FORCED_FADE_FRACTION, 0.0), 1.0) ** 2
    got = ratio(area, lambda tree: light_power.build_planar_window(tree, radius),
                Vector((0.0, 0.0, -fraction * radius)), Vector((0.0, 0.0, 0.0)))
    rows.append({"case": f"planar d/R {fraction}", "want": want, "got": got})

result_path.write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows}, indent=1))
