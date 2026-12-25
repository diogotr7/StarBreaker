"""Headless Blender probe for ``test_relief_pom_host_material_blender.py`` (WOR-1388).

One mesh: a host quad (slot 0) and two decal quads just above it (slot 1). The host material
is a synthetic ``SB To Principled standard`` surface whose albedo is its ``UVMap`` (u, v, 0.5),
with no reflectance (diffuse only). The decal material is a translated relief POM made into the
WOR-1378 multiply overlay; its albedo is its own UV, its alpha the alpha of its own ``Color``
and its normal a fixed tilt. Decal A's own alpha is 1, decal B's 0; the host's ``Color``
alpha is 0.5, so a decal that reads the host layers gets the wrong coverage.

As the exporter writes it (WOR-2500), the decal faces hold the host's values in
``starbreaker_decal_host_uv`` / ``starbreaker_decal_host_color`` and their own in the plain
layers. The probe builds the host clone for the decal faces (WOR-2511), lights
the plane with one sun from straight above and renders a top view in Cycles. It writes the
linear colour at decal A, decal B and a bare host point, with the albedos the host and decal
layers give there, to the JSON file named after ``--``. All values are synthetic.
A second argument ``tangent`` or ``bitangent`` (WOR-2618) makes the decal albedo
``0.5 + 0.5 * axis`` of its frame, read in a node group the way the emitters read it (a
Tangent node, or a Normal Map node with the colour (0.5, 1, 0.5), on ``UVMap``). The decal
faces have zero UV area, so MikkTSpace has no tangent there; the clone must read the frame
from ``starbreaker_decal_tangent`` (the game tangent and its bitangent sign, object space).
The argument ``edge`` or ``edge-overlay`` (WOR-3420) ends the host at x = -1, half way under
decal A, and draws the decal as the clone or as the overlay, cut at the edge of the host.
The argument ``Illum`` or ``MeshDecal`` (WOR-3529) gives the decal that shader family, and makes
the host a black surface that only reflects; the decal's normal is then the host's.
"""

import json
import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
from starbreaker_addon.runtime.constants import PROP_SHADER_FAMILY  # noqa: E402
from starbreaker_addon.runtime.importer.decals import DecalsMixin  # noqa: E402
from starbreaker_addon.runtime.importer.groups import GroupsMixin  # noqa: E402
from starbreaker_addon.runtime.importer.relief_pom_host_material import (  # noqa: E402
    build_relief_pom_host_material,
)
from starbreaker_addon.runtime.importer.relief_pom_overlay import relief_pom_multiply_overlay  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group  # noqa: E402

ARGS = sys.argv[sys.argv.index("--") + 1 :]
result_path = Path(ARGS[0])
DECAL_UV = (0.5, 0.25)  # decal albedo = (0.5, 0.25, 0.5)
DECAL_NORMAL = (0.6, 0.0, 0.8)  # cos to the sun = 0.8
FAMILY = next((a for a in ARGS[1:] if a in ("Illum", "MeshDecal")), None)
FRAME_AXIS = next((a for a in ARGS[1:] if a in ("tangent", "bitangent")), None)
GAME_TANGENT = (0.6, 0.8, 0.0, 1.0)  # object space; the bitangent is -w * cross(N, T) in Blender's V


def host_uv(x, y):
    return (0.2 + 0.15 * (x + 2.0), 0.3 + 0.1 * (y + 2.0))


for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj, do_unlink=True)
scene = bpy.context.scene

EDGE = next((a for a in ARGS[1:] if a.startswith("edge")), None)
quads = [(-1.0 if EDGE else -2.0, -2.0, 2.0, 2.0, 0.0), (-1.4, -0.4, -0.6, 0.4, 0.001), (0.6, -0.4, 1.4, 0.4, 0.001)]
verts, faces = [], []
for x0, y0, x1, y1, z in quads:
    base = len(verts)
    verts += [(x0, y0, z), (x1, y0, z), (x1, y1, z), (x0, y1, z)]
    faces.append((base, base + 1, base + 2, base + 3))
mesh = bpy.data.meshes.new("relief_host_material_probe")
mesh.from_pydata(verts, [], faces)
uv = mesh.uv_layers.new(name="UVMap")
color = mesh.color_attributes.new("Color", "FLOAT_COLOR", "CORNER")
host_uv_layer = mesh.attributes.new("starbreaker_decal_host_uv", "FLOAT2", "CORNER")
host_color = mesh.attributes.new("starbreaker_decal_host_color", "BYTE_COLOR", "CORNER")
game_tangent = mesh.attributes.new("starbreaker_decal_tangent", "FLOAT_COLOR", "CORNER")
for loop in mesh.loops:
    x, y, _z = verts[loop.vertex_index]
    face = loop.index // 4
    if face == 0:
        uv.data[loop.index].uv = host_uv(x, y)
        color.data[loop.index].color = (1.0, 1.0, 1.0, 0.5)
    else:
        uv.data[loop.index].uv = DECAL_UV
        color.data[loop.index].color = (1.0, 1.0, 1.0, 1.0 if face == 1 else 0.0)
    # the host's values on a decal corner, the plain values elsewhere (the exporter's rule)
    host_uv_layer.data[loop.index].vector = host_uv(x, y) if face else uv.data[loop.index].uv
    host_color.data[loop.index].color = (1.0, 1.0, 1.0, 0.5) if face else color.data[loop.index].color
    game_tangent.data[loop.index].color = GAME_TANGENT if face else (1.0, 0.0, 0.0, 1.0)
mesh.polygons[1].material_index = mesh.polygons[2].material_index = 1


def surface_material(name):
    material = bpy.data.materials.new(name)
    material.use_nodes = True
    tree = material.node_tree
    tree.nodes.clear()
    surface = tree.nodes.new("ShaderNodeGroup")
    surface.node_tree = ensure_to_principled_group("standard")
    surface.inputs["Reflectance"].default_value = (0.0, 0.0, 0.0)
    output = tree.nodes.new("ShaderNodeOutputMaterial")
    tree.links.new(surface.outputs[0], output.inputs[0])
    return material, tree, surface


def uv_albedo(tree, surface):
    uv_node = tree.nodes.new("ShaderNodeUVMap")
    uv_node.uv_map = "UVMap"
    split = tree.nodes.new("ShaderNodeSeparateXYZ")
    join = tree.nodes.new("ShaderNodeCombineXYZ")
    join.inputs[2].default_value = 0.5
    tree.links.new(uv_node.outputs[0], split.inputs[0])
    tree.links.new(split.outputs[0], join.inputs[0])
    tree.links.new(split.outputs[1], join.inputs[1])
    tree.links.new(join.outputs[0], surface.inputs["Albedo"])


host, host_tree, host_surface = surface_material("host")
if FAMILY is None:
    uv_albedo(host_tree, host_surface)
else:
    host_surface.inputs["Albedo"].default_value = (0.0, 0.0, 0.0)
    host_surface.inputs["Reflectance"].default_value = (0.04, 0.04, 0.04)  # paint: multiple scattering is small

def frame_albedo(tree, surface, axis):
    """Albedo = 0.5 + 0.5 * the frame axis, read in a group as the emitters read it."""
    group = bpy.data.node_groups.new(f"SB Frame {axis}", "ShaderNodeTree")
    group.interface.new_socket(name="Albedo", in_out="OUTPUT", socket_type="NodeSocketVector")
    out = group.nodes.new("NodeGroupOutput")
    if axis == "tangent":
        node = group.nodes.new("ShaderNodeTangent")
        node.direction_type, node.uv_map = "UV_MAP", "UVMap"
    else:
        node = group.nodes.new("ShaderNodeNormalMap")
        node.space, node.uv_map = "TANGENT", "UVMap"
        node.inputs["Strength"].default_value = 1.0
        node.inputs["Color"].default_value = (0.5, 1.0, 0.5, 1.0)
    half = group.nodes.new("ShaderNodeVectorMath")
    half.operation = "MULTIPLY_ADD"
    half.inputs[1].default_value = (0.5, 0.5, 0.5)
    half.inputs[2].default_value = (0.5, 0.5, 0.5)
    group.links.new(node.outputs[0], half.inputs[0])
    group.links.new(half.outputs[0], out.inputs[0])
    node = tree.nodes.new("ShaderNodeGroup")
    node.node_tree = group
    tree.links.new(node.outputs[0], surface.inputs["Albedo"])


def expected_axis():
    t = GAME_TANGENT
    if FRAME_AXIS == "tangent":
        return list(t[:3])
    # N = +Z: cross(N, T) = (-ty, tx, 0)
    return [-t[3] * -t[1], -t[3] * t[0], 0.0]


decal, decal_tree, decal_surface = surface_material("decal")
if FRAME_AXIS is None:
    uv_albedo(decal_tree, decal_surface)
else:
    frame_albedo(decal_tree, decal_surface, FRAME_AXIS)
vertex_color = decal_tree.nodes.new("ShaderNodeVertexColor")
vertex_color.layer_name = "Color"
decal_tree.links.new(vertex_color.outputs["Alpha"], decal_surface.inputs["Alpha"])
if FAMILY is None:
    decal_surface.inputs["Normal"].default_value = DECAL_NORMAL
else:
    decal[PROP_SHADER_FAMILY] = FAMILY
assert relief_pom_multiply_overlay(decal), "overlay not built"

mesh.materials.append(host)
mesh.materials.append(decal)
assert mesh.uv_layers.active.name == "UVMap" and mesh.uv_layers.active_render.name == "UVMap"
clone = host.copy()
assert build_relief_pom_host_material(clone, decal), "host clone not built"
mesh.materials.append(clone)
if EDGE:
    importer = type("Importer", (DecalsMixin, GroupsMixin), {})()
    for material in (decal, clone):
        importer._cut_relief_decal_at_hull_edge(material)
mesh.polygons[1].material_index = mesh.polygons[2].material_index = 1 if EDGE == "edge-overlay" else 2

obj = bpy.data.objects.new("probe", mesh)
scene.collection.objects.link(obj)
sun_data = bpy.data.lights.new("sun", "SUN")
sun_data.energy = 3.0
sun_data.angle = 0.0
sun = bpy.data.objects.new("sun", sun_data)
scene.collection.objects.link(sun)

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

scene.render.film_transparent = True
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
    """Linear RGB at scene coordinates (x, y) of the top view, and the host albedo there."""
    column = int((x / 4.0 + 0.5) * width)
    row = int((y / 4.0 + 0.5) * height)
    index = (row * width + column) * 4
    # the pixel centre, where the host albedo is read
    cx = ((column + 0.5) / width - 0.5) * 4.0
    cy = ((row + 0.5) / height - 0.5) * 4.0
    u, v = host_uv(cx, cy)
    return {"rgb": pixels[index : index + 3], "alpha": pixels[index + 3], "host_albedo": [u, v, 0.5]}


result_path.write_text(
    json.dumps(
        {
            "decal_albedo": [DECAL_UV[0], DECAL_UV[1], 0.5]
            if FRAME_AXIS is None
            else [0.5 + 0.5 * a for a in expected_axis()],
            "cos": DECAL_NORMAL[2],
            "covered": at(-0.8 if EDGE else -1.0, 0.0),
            "past_edge": at(-1.2, 0.0),
            "uncovered": at(1.0, 0.0),
            "bare": at(0.0, 1.2),
        }
    ),
    encoding="utf-8",
)
