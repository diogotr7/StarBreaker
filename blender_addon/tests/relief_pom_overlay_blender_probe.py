"""Headless Blender probe for ``test_relief_pom_overlay_blender.py`` (WOR-1378).

A host plane with an emission colour, and above it two decal planes whose material is a
synthetic ``SB To Principled standard`` surface made into a relief POM multiply
(``relief_pom_multiply_overlay``): albedo 0.5 grey, alpha 1 on the left decal and 0 on the
right one. Renders a top view in Cycles and writes the linear colour at the centre of each
decal and of a bare host area to the JSON file named after ``--``.
"""

import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.constants import PROP_SHADER_FAMILY  # noqa: E402
from starbreaker_addon.runtime.importer.graph_emit import COLOR_ATTRIBUTE  # noqa: E402
from starbreaker_addon.runtime.importer.relief_pom_overlay import relief_pom_multiply_overlay  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group  # noqa: E402

result_path = Path(sys.argv[sys.argv.index("--") + 1])
HOST = (0.8, 0.4, 0.1)  # synthetic test colour
DECAL_ALBEDO = (0.5, 0.5, 0.5)

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj, do_unlink=True)
scene = bpy.context.scene


def plane(name, x, z, size, material):
    bpy.ops.mesh.primitive_plane_add(size=size, location=(x, 0.0, z))
    obj = bpy.context.active_object
    obj.name = name
    obj.data.materials.append(material)
    return obj


host = bpy.data.materials.new("host")
host.use_nodes = True
nodes = host.node_tree.nodes
nodes.clear()
emission = nodes.new("ShaderNodeEmission")
emission.inputs["Color"].default_value = (*HOST, 1.0)
host_output = nodes.new("ShaderNodeOutputMaterial")
host.node_tree.links.new(emission.outputs[0], host_output.inputs[0])


def decal(name, alpha):
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    tree = material.node_tree
    tree.nodes.clear()
    surface = tree.nodes.new("ShaderNodeGroup")
    surface.node_tree = ensure_to_principled_group("standard")
    surface.inputs["Albedo"].default_value = DECAL_ALBEDO
    surface.inputs["Alpha"].default_value = alpha
    output = tree.nodes.new("ShaderNodeOutputMaterial")
    tree.links.new(surface.outputs[0], output.inputs[0])
    assert relief_pom_multiply_overlay(material), "overlay not built"
    return material


def vertex_colour_group():
    """A graph group as ``graph_emit`` makes it: albedo times the vertex colour, vertex alpha."""
    tree = bpy.data.node_groups.new("SB Synthetic relief", "ShaderNodeTree")
    tree.interface.new_socket("albedo", in_out="OUTPUT", socket_type="NodeSocketVector")
    tree.interface.new_socket("alpha", in_out="OUTPUT", socket_type="NodeSocketFloat")
    read = tree.nodes.new("ShaderNodeVertexColor")
    read.layer_name = COLOR_ATTRIBUTE
    times = tree.nodes.new("ShaderNodeVectorMath")
    times.operation = "MULTIPLY"
    times.inputs[1].default_value = DECAL_ALBEDO
    group_output = tree.nodes.new("NodeGroupOutput")
    tree.links.new(read.outputs["Color"], times.inputs[0])
    tree.links.new(times.outputs[0], group_output.inputs["albedo"])
    tree.links.new(read.outputs["Alpha"], group_output.inputs["alpha"])
    return tree


def coloured_decal(source, family):
    material = bpy.data.materials.new(family)
    material.use_nodes = True
    tree = material.node_tree
    tree.nodes.clear()
    graph = tree.nodes.new("ShaderNodeGroup")
    graph.node_tree = source
    surface = tree.nodes.new("ShaderNodeGroup")
    surface.node_tree = ensure_to_principled_group("standard")
    tree.links.new(graph.outputs["albedo"], surface.inputs["Albedo"])
    tree.links.new(graph.outputs["alpha"], surface.inputs["Alpha"])
    output = tree.nodes.new("ShaderNodeOutputMaterial")
    tree.links.new(surface.outputs[0], output.inputs[0])
    material[PROP_SHADER_FAMILY] = family
    assert relief_pom_multiply_overlay(material), "overlay not built"
    return material


plane("host", 0.0, 0.0, 4.0, host)
plane("covered", -0.8, 0.001, 0.6, decal("covered", 1.0))
plane("uncovered", 0.8, 0.001, 0.6, decal("uncovered", 0.0))
shared_group = vertex_colour_group()
for y, family in ((0.0, "Illum"), (-1.2, "MeshDecal")):
    coloured = plane(family, 0.0, 0.001, 0.6, coloured_decal(shared_group, family))
    coloured.location.y = y
    colours = coloured.data.color_attributes.new(COLOR_ATTRIBUTE, "BYTE_COLOR", "CORNER")
    for corner in colours.data:
        corner.color_srgb = (1.0, 0.0, 1.0, 0.5)

camera_data = bpy.data.cameras.new("camera")
camera_data.type = "ORTHO"
camera_data.ortho_scale = 4.0
camera = bpy.data.objects.new("camera", camera_data)
camera.location = (0.0, 0.0, 5.0)
scene.collection.objects.link(camera)
scene.camera = camera
world = bpy.data.worlds.new("black")
world.use_nodes = True
world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.0
scene.world = world

scene.render.engine = "CYCLES"
scene.cycles.device = "CPU"
scene.cycles.samples = 16
scene.cycles.use_denoising = False
scene.render.resolution_x = scene.render.resolution_y = 40
scene.view_settings.view_transform = "Standard"
scene.render.image_settings.file_format = "OPEN_EXR"
scene.render.filepath = str(result_path.with_suffix(".exr"))
bpy.ops.render.render(write_still=True)

image = bpy.data.images.load(scene.render.filepath)
width, height = image.size
pixels = list(image.pixels)


def at(x, y):
    """Linear RGB at scene coordinates (x, y) of the top view."""
    column = int((x / 4.0 + 0.5) * width)
    row = int((y / 4.0 + 0.5) * height)
    index = (row * width + column) * 4
    return pixels[index : index + 3]


result_path.write_text(
    json.dumps(
        {
            "host": HOST, "albedo": DECAL_ALBEDO, "covered": at(-0.8, 0.0), "uncovered": at(0.8, 0.0),
            "bare": at(0.0, 1.2), "illum_coloured": at(0.0, 0.0),
            "mesh_decal_coloured": at(0.0, -1.2),
            # Other materials share the graph group: it keeps its vertex colour read.
            "shared_group_reads": len(shared_group.nodes["Color Attribute"].outputs["Color"].links),
        }
    ),
    encoding="utf-8",
)
