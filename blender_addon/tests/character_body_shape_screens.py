"""Body sliders screenshots (WOR-1673): one character at the game's body and at a shaped body.

Run: blender -b --factory-startup --python <this> -- <package scene.blend> <output.png> [key=value ...]

Workbench (shape only, not material). The left half is every slider at 1, the
right half the `key=value` settings (default: a shaped body). The camera
frames the character from the front and three-quarters, the same for both.
Game data: never in the repository.
"""

import sys
from pathlib import Path

import bpy
import numpy as np
from mathutils import Vector

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

argv = sys.argv[sys.argv.index("--") + 1:]
blend, out = argv[0], Path(argv[1])
SHAPED = {"height": 1.1, "head": 0.92, "shoulders": 1.2, "chest": 1.15, "waist": 0.9, "hips": 1.1, "arms": 1.3, "legs": 1.25}
for pair in argv[2:]:
    key, value = pair.split("=")
    SHAPED[key] = float(value)

import starbreaker_addon  # noqa: E402
from starbreaker_addon.runtime.constants import PROP_PACKAGE_ROOT  # noqa: E402

bpy.ops.wm.open_mainfile(filepath=blend)
starbreaker_addon.register()
from starbreaker_addon.character import armour_scene, body_shape, state  # noqa: E402
from starbreaker_addon.character.body_shape_scene import OBJECT_PROP  # noqa: E402

root = next(o for o in bpy.data.objects if o.get(PROP_PACKAGE_ROOT) and o.parent is None)
root["starbreaker_export_root"] = str(Path(blend).parents[2])
armour_scene.apply_outfit(bpy.context, root, None)
state.get(bpy.context.scene).package_root = root
scene = bpy.context.scene
scene.render.engine = "BLENDER_WORKBENCH"
scene.display.shading.light = "STUDIO"
scene.display.shading.color_type = "OBJECT"
scene.render.resolution_x, scene.render.resolution_y = 900, 1200
scene.render.film_transparent = False


def visible_bounds() -> tuple[Vector, Vector]:
    dg = bpy.context.evaluated_depsgraph_get()
    points = []
    for obj in scene.objects:
        if obj.type != "MESH" or not obj.visible_get():
            continue
        ev = obj.evaluated_get(dg)
        mesh = ev.to_mesh()
        if len(mesh.vertices):
            co = np.empty(len(mesh.vertices) * 3, dtype=np.float32)
            mesh.vertices.foreach_get("co", co)
            m = np.array(obj.matrix_world)
            co = co.reshape(-1, 3) @ m[:3, :3].T + m[:3, 3]
            points.append(co)
        ev.to_mesh_clear()
    allp = np.concatenate(points)
    return Vector(allp.min(0)), Vector(allp.max(0))


def shot(values: dict, path: Path, camera) -> None:
    group = getattr(root, OBJECT_PROP)
    for slider in body_shape.SLIDERS:
        setattr(group, slider.key, float(values.get(slider.key, 1.0)))
    bpy.context.view_layer.update()
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)


low, high = visible_bounds()
centre = (low + high) / 2
size = max(high - low)
cam_data = bpy.data.cameras.new("body_cam")
cam_data.type = "ORTHO"
cam_data.ortho_scale = size * 1.35  # room for the tallest setting
camera = bpy.data.objects.new("body_cam", cam_data)
scene.collection.objects.link(camera)
scene.camera = camera
up = Vector((0, 0, 1))
# The character faces the package root's +Y; look from there, 30° round.
forward = (root.matrix_world.to_3x3() @ Vector((0.5, 1.0, 0.0))).normalized()
camera.location = centre + forward * size * 3
camera.rotation_euler = (centre - camera.location).to_track_quat("-Z", "Y").to_euler()

out.parent.mkdir(parents=True, exist_ok=True)
left, right = out.with_name(out.stem + "_a.png"), out.with_name(out.stem + "_b.png")
shot({}, left, camera)
shot(SHAPED, right, camera)
a, b = bpy.data.images.load(str(left)), bpy.data.images.load(str(right))
w, h = a.size
pa = np.array(a.pixels[:]).reshape(h, w, 4)
pb = np.array(b.pixels[:]).reshape(h, w, 4)
both = np.concatenate([pa, pb], axis=1)
image = bpy.data.images.new("both", width=2 * w, height=h)
image.pixels = both.ravel()
image.filepath_raw = str(out)
image.file_format = "PNG"
image.save()
print("WROTE", out, "shaped:", SHAPED)
