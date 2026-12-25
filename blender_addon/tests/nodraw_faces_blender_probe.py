"""Probe for ``test_nodraw_faces_blender.py`` (WOR-3495): NoDraw faces leave the evaluated mesh.

blender -b --factory-startup --python nodraw_faces_blender_probe.py -- <result.json>

A red plate and a NoDraw sheet with the same four corners, in one mesh whose slots are
linked to the object (as the material refresh leaves them), above a green floor. Writes
the evaluated face materials and the colour a camera sees.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.constants import PROP_TEMPLATE_KEY  # noqa: E402
from starbreaker_addon.runtime.importer import nodraw_faces  # noqa: E402

out = Path(sys.argv[sys.argv.index("--") + 1:][0])
for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene


def material(name: str, bl_idname: str, colour=None, template: str = "hard_surface") -> bpy.types.Material:
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nodes = mat.node_tree.nodes
    nodes.clear()
    shader = nodes.new(bl_idname)
    if colour is not None:
        shader.inputs["Color"].default_value = (*colour, 1.0)
    mat.node_tree.links.new(shader.outputs[0], nodes.new("ShaderNodeOutputMaterial").inputs[0])
    mat[PROP_TEMPLATE_KEY] = template
    return mat


def quads(name: str, z: float, slots: list[bpy.types.Material]) -> bpy.types.Object:
    corners = [(-1.0, -1.0, z), (1.0, -1.0, z), (1.0, 1.0, z), (-1.0, 1.0, z)]
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(corners * len(slots), [], [tuple(range(4 * i, 4 * i + 4)) for i in range(len(slots))])
    for index, polygon in enumerate(mesh.polygons):
        mesh.materials.append(bpy.data.materials.new(f"{name} data"))  # what the library mesh carries
        polygon.material_index = index
    obj = bpy.data.objects.new(name, mesh)
    scene.collection.objects.link(obj)
    for slot, mat in zip(obj.material_slots, slots):
        slot.link = "OBJECT"
        slot.material = mat
    return obj


plate = material("plate", "ShaderNodeEmission", (1.0, 0.0, 0.0))
nodraw = material("stencil", "ShaderNodeBsdfTransparent", template="nodraw")
drawn = material("stencil in another paint", "ShaderNodeEmission", (0.0, 0.0, 1.0))
hull = quads("hull", 1.0, [nodraw, plate])
clean = quads("clean", 5.0, [plate])
clean.location.x = 10.0
quads("floor", 0.0, [material("floor", "ShaderNodeEmission", (0.0, 1.0, 0.0))])

camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
scene.collection.objects.link(camera)
camera.location = (0.2, 0.1, 4.0)
camera.data.lens = 200.0
scene.camera = camera
scene.render.engine = "CYCLES"
scene.cycles.samples = 1
scene.cycles.use_denoising = False  # a data render: the pixel value is the result
scene.view_settings.view_transform = "Raw"
scene.render.resolution_x = scene.render.resolution_y = 8
scene.render.image_settings.file_format = "OPEN_EXR"

report: dict = {"blender": bpy.app.version_string}


def state(tag: str) -> None:
    scene.render.filepath = str(out.with_name(f"{tag}.exr"))
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(scene.render.filepath)
    evaluated = hull.evaluated_get(bpy.context.evaluated_depsgraph_get())
    report[tag] = {
        "faces": [evaluated.material_slots[p.material_index].material.name for p in evaluated.data.polygons],
        "source_faces": len(hull.data.polygons),
        "pixel": [round(v, 3) for v in image.pixels[:3]],
        "modifiers": {o.name: [m.name for m in o.modifiers] for o in (hull, clean)},
    }


state("see_through")
nodraw_faces.hide_nodraw_faces(hull)
nodraw_faces.hide_nodraw_faces(clean)
nodraw_faces.hide_nodraw_faces(hull)  # a second material refresh
state("hidden")
hull.material_slots[0].material = drawn  # a paint that draws the slot
hull.material_slots[1].material = nodraw  # and hides the other
nodraw_faces.hide_nodraw_faces(hull)
state("other_paint")
hull.material_slots[1].material = plate
nodraw_faces.hide_nodraw_faces(hull)
state("all_drawn")
out.write_text(json.dumps(report, indent=1), encoding="utf-8")
