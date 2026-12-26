"""Headless Blender probe for ``test_raised_sheets_blender.py`` (WOR-3324).

A panel 0.3 m above the ground carries a sheet 6 mm above it and a plate 50 mm above it (three
material slots of one mesh). One low sun shines along +X, so every step throws a shadow ten times
its height. The probe renders before and after ``clear_raised_sheet_shadows`` and writes the pixel
values, and the slot materials, to the JSON file named after ``--``. All values are synthetic.

At the end it adds a small object, as the pass of the projected decals does just before this pass:
Blender has not made its world matrix yet, and its sheet is 6 mm high only in the scale of its parent.
"""

import json
import sys
import tempfile
from pathlib import Path

import bpy
from mathutils import Vector

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.constants import PROP_MATERIAL_IDENTITY, PROP_SUBMATERIAL_JSON  # noqa: E402
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer.raised_sheets import clear_raised_sheet_shadows  # noqa: E402

result_path = Path(sys.argv[sys.argv.index("--") + 1])
bpy.ops.wm.read_factory_settings(use_empty=True)
scene = bpy.context.scene


def material(name, color):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    mat.node_tree.nodes.clear()
    shader = mat.node_tree.nodes.new("ShaderNodeBsdfDiffuse")
    shader.inputs["Color"].default_value = (*color, 1.0)
    output = mat.node_tree.nodes.new("ShaderNodeOutputMaterial")
    mat.node_tree.links.new(shader.outputs[0], output.inputs["Surface"])
    mat[PROP_SUBMATERIAL_JSON] = json.dumps(
        {"shader_family": "HardSurface", "alpha_config": {"opacity": 1.0, "alpha_test": 0.0}})
    mat[PROP_MATERIAL_IDENTITY] = name
    return mat


def add(name, quads, materials):
    """``quads``: (x0, x1, y0, y1, z) per material slot, all facing up."""
    points, faces = [], []
    for x0, x1, y0, y1, z in quads:
        faces.append(range(len(points), len(points) + 4))
        points += [(x0, y0, z), (x1, y0, z), (x1, y1, z), (x0, y1, z)]
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(points, [], [tuple(f) for f in faces])
    for index, mat in enumerate(materials):
        mesh.materials.append(mat)
        mesh.polygons[index].material_index = index
    obj = bpy.data.objects.new(name, mesh)
    scene.collection.objects.link(obj)
    return obj


root = bpy.data.objects.new("package", None)
scene.collection.objects.link(root)
paint, stripe, plate = material("paint", (0.5,) * 3), material("stripe", (0.8, 0.1, 0.1)), material("plate", (0.5,) * 3)
ship = add("ship", [(-1, 1, -1, 1, 0), (-0.8, -0.4, -0.2, 0.2, 0.006), (0.2, 0.6, -0.2, 0.2, 0.05)], [paint, stripe, plate])
ground = add("ground", [(-5, 5, -5, 5, -0.3)], [stripe])  # the sheet's material on a surface that is no sheet
ship.parent = ground.parent = root

sun = bpy.data.objects.new("sun", bpy.data.lights.new("sun", "SUN"))
sun.data.energy, sun.data.angle = 10.0, 0.0
sun.rotation_euler = Vector((1.0, 0.0, -0.1)).to_track_quat("-Z", "Y").to_euler()
camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
camera.data.type, camera.data.ortho_scale, camera.location = "ORTHO", 6.0, (1.0, 0.0, 5.0)
scene.collection.objects.link(sun)
scene.collection.objects.link(camera)
scene.camera = camera
scene.render.engine = "CYCLES"
scene.cycles.device = "CPU"
scene.cycles.samples = 4  # a data render: it reads pixel values
scene.cycles.use_denoising = False
scene.render.resolution_x = scene.render.resolution_y = 600
scene.render.image_settings.file_format = "OPEN_EXR"
POINTS = {"sheet": (-0.6, 0.0), "beside_sheet": (-0.37, 0.0), "lit_panel": (-0.9, 0.0),
          "beside_plate": (0.8, 0.0), "ground_behind_panel": (2.0, 0.0), "lit_ground": (2.0, 1.5)}


def pixels():
    with tempfile.TemporaryDirectory(dir=result_path.parent) as folder:
        scene.render.filepath = str(Path(folder) / "shot.exr")
        bpy.ops.render.render(write_still=True)
        image = bpy.data.images.load(scene.render.filepath)
        data = list(image.pixels)
        bpy.data.images.remove(image)
    out = {}
    for name, (x, y) in POINTS.items():
        column, row = int((x - 1.0 + 3.0) * 100), int((y + 3.0) * 100)
        out[name] = data[4 * (600 * row + column)]
    return out


importer = object.__new__(PackageImporter)
bpy.context.view_layer.update()
report = {"before": pixels()}
report["cleared"] = clear_raised_sheet_shadows(importer, root)
report["after"] = pixels()
first = [slot.material.name for slot in ship.material_slots]
report["again"] = clear_raised_sheet_shadows(importer, root)
report["same_materials"] = first == [slot.material.name for slot in ship.material_slots]
report["changed_slots"] = [i for i, m in enumerate((paint, stripe, plate)) if ship.material_slots[i].material != m]
report["mesh_materials_kept"] = list(ship.data.materials) == [paint, stripe, plate]
report["ground_kept"] = ground.material_slots[0].material == stripe
report["copy_identity"] = ship.material_slots[1].material.get(PROP_MATERIAL_IDENTITY)
small = add("small", [(-1, 1, -1, 1, 0), (-0.2, 0.2, -0.2, 0.2, 0.03)], [paint, stripe])
holder = bpy.data.objects.new("holder", None)
scene.collection.objects.link(holder)
holder.parent, holder.location, holder.scale = root, (100.0, 0.0, 0.0), (0.2,) * 3
small.parent = holder
importer.context = bpy.context
importer.apply_raised_sheet_shadows(root)
report["new_small_object"] = [i for i, m in enumerate((paint, stripe)) if small.material_slots[i].material != m]
result_path.write_text(json.dumps(report), encoding="utf-8")
