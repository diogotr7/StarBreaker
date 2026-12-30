"""Probe for ``test_glass_panes_blender.py`` (WOR-3667): the panes of a window move apart.

blender -b --factory-startup --python glass_panes_blender_probe.py -- <result.json>

An outer pane (red) with a frame quad on one shared edge, and an inner pane (blue) that faces
the other way and lies 0.002 mm outside the outer one, as rounding leaves it. Both draw nothing from behind. Below them a green
floor. Writes the evaluated corners and how much of its picture a camera 60 m above sees in
the colour of the outer pane. The panes are tilted: on a flat one the rounding is the same in
every pixel.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy
from mathutils import Vector

sys.path[:0] = [str(Path(__file__).resolve().parents[1]), str(Path(__file__).resolve().parent)]
from node_group_report import described  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_SHADER_FAMILY,
    PROP_SUBMATERIAL_JSON,
    PROP_TEMPLATE_KEY,
)
from starbreaker_addon.runtime.importer import glass_panes, nodraw_faces  # noqa: E402

out = Path(sys.argv[sys.argv.index("--") + 1:][0])
for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene


def material(name: str, colour, family: str = "GlassPBR", cull: bool = True, template: str = "glass"):
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    nodes, links = mat.node_tree.nodes, mat.node_tree.links
    nodes.clear()
    shader = nodes.new("ShaderNodeEmission")
    shader.inputs["Color"].default_value = (*colour, 1.0)
    surface = shader.outputs[0]
    if cull:
        mix = nodes.new("ShaderNodeMixShader")
        links.new(nodes.new("ShaderNodeNewGeometry").outputs["Backfacing"], mix.inputs[0])
        links.new(surface, mix.inputs[1])
        links.new(nodes.new("ShaderNodeBsdfTransparent").outputs[0], mix.inputs[2])
        surface = mix.outputs[0]
    links.new(surface, nodes.new("ShaderNodeOutputMaterial").inputs[0])
    mat[PROP_SHADER_FAMILY] = family
    mat[PROP_TEMPLATE_KEY] = template
    mat[PROP_SUBMATERIAL_JSON] = json.dumps({"alpha_config": {"cull_back": cull}})
    return mat


def mesh_object(name: str, corners, faces, slots) -> bpy.types.Object:
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(corners, [], faces)
    for index, polygon in enumerate(mesh.polygons):
        mesh.materials.append(bpy.data.materials.new(f"{name} data"))  # what the library mesh carries
        polygon.material_index = index
    obj = bpy.data.objects.new(name, mesh)
    scene.collection.objects.link(obj)
    for slot, mat in zip(obj.material_slots, slots):
        slot.link = "OBJECT"
        slot.material = mat
    return obj


def square(z: float):
    return [(-1.0, -1.0, z), (1.0, -1.0, z), (1.0, 1.0, z), (-1.0, 1.0, z)]


UP, DOWN = (0, 1, 2, 3), (3, 2, 1, 0)
glass = material("glass", (1.0, 0.0, 0.0))
both_sides = material("two-sided glass", (1.0, 0.0, 0.0), cull=False)
hull = material("hull", (1.0, 1.0, 1.0), family="HardSurface", cull=True, template="hard_surface")
nodraw = material("stencil", (0.0, 0.0, 0.0), family="NoDraw", cull=False, template="nodraw")
# Corners 4 and 5 are of the frame only; corners 1 and 2 are of the pane and the frame.
outer = mesh_object(
    "outer", [*square(1.0), (2.0, -1.0, 1.0), (2.0, 1.0, 1.0)], [UP, (1, 4, 5, 2)], [glass, hull])
inner = mesh_object("inner", square(1.000002), [DOWN], [material("inner glass", (0.0, 0.0, 1.0))])
for pane in (outer, inner):
    pane.rotation_euler = (0.35, 0.2, 0.0)
opaque = mesh_object("opaque", square(5.0), [UP], [hull])
opaque.location.x = 10.0
mesh_object("floor", square(0.0), [UP], [material("floor", (0.0, 1.0, 0.0), family="HardSurface", cull=False)])

camera = bpy.data.objects.new("camera", bpy.data.cameras.new("camera"))
scene.collection.objects.link(camera)
camera.location = outer.rotation_euler.to_matrix() @ Vector((0.0, 0.0, 1.0))  # above the middle of the panes
camera.location.z += 60.0
camera.data.type = "ORTHO"
camera.data.ortho_scale = 1.4
scene.camera = camera
scene.render.engine = "CYCLES"
scene.cycles.samples = 1
scene.cycles.use_denoising = False  # a data render: the pixel value is the result
scene.view_settings.view_transform = "Raw"
scene.render.resolution_x = scene.render.resolution_y = 48
scene.render.image_settings.file_format = "OPEN_EXR"

report: dict = {"blender": bpy.app.version_string}
report["groups"] = [described(group(slots)) for slots in ((3,), (0, 2, 21))
                    for group in (nodraw_faces._delete_group, glass_panes._offset_group)]


def state(tag: str) -> None:
    scene.render.filepath = str(out.with_name(f"{tag}.exr"))
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(scene.render.filepath)
    graph = bpy.context.evaluated_depsgraph_get()
    report[tag] = {
        # Tenths of a millimetre, as whole numbers.
        "height": {
            o.name: [round((v.co.z - 1.0) * 1e4, 1) for v in o.evaluated_get(graph).data.vertices]
            for o in (outer, inner)
        },
        "source_height": [round((v.co.z - 1.0) * 1e4, 1) for v in outer.data.vertices],
        "outer_pane_share": sum(red > 0.5 for red in image.pixels[:][0::4]) / 48**2,
        "modifiers": {o.name: [m.name for m in o.modifiers] for o in (outer, inner, opaque)},
    }


def refresh() -> None:
    for obj in (outer, inner, opaque):
        nodraw_faces.hide_nodraw_faces(obj)
        glass_panes.separate_glass_panes(obj)


state("joined")
refresh()
refresh()  # a second material refresh
state("apart")
outer.material_slots[1].material = nodraw  # a paint that hides the frame
refresh()
state("with_nodraw")
outer.material_slots[0].material = both_sides
outer.material_slots[1].material = hull
refresh()
state("two_sided")
out.write_text(json.dumps(report, indent=1), encoding="utf-8")
