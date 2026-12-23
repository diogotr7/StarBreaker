"""Checks the node tree test file in Blender: open, compare, save, open, compare.

    cargo run -p starbreaker-blend --example node_tree_fixture -- <dir>/fixture.blend
    blender -b --factory-startup --disable-autoexec --python-exit-code 1 \
        --python crates/starbreaker-blend/tests/data/node_tree_roundtrip.py -- <dir>/fixture.blend

Run it in each supported Blender version. `EXPECTED` is written by hand, not taken
from the Rust code. It also evaluates the driver with scripts turned off and renders
the material, so the group must work and not only load.
"""
import os
import sys

import bpy

INF = 3.4028234663852886e38
GROUP_INPUTS = {
    "Socket_0": ("Gain", "NodeSocketFloat", 0.25),
    "Socket_1": ("Offset", "NodeSocketVector", (1.0, 2.0, 3.0)),
    "Socket_2": ("Tint", "NodeSocketColor", (0.1, 0.2, 0.3, 1.0)),
    "Socket_3": ("Mode", "NodeSocketInt", 3),
    "Socket_4": ("Enabled", "NodeSocketBool", True),
    "Socket_5": ("Under", "NodeSocketShader", None),
}
GROUP_OUTPUTS = {"Socket_6": ("Shader", "NodeSocketShader", None), "Socket_7": ("Value", "NodeSocketFloat", 0.0)}
SECOND = {"Socket_0": 0.75, "Socket_1": (0.5, 0.25, 0.125), "Socket_2": (0.4, 0.6, 0.8, 1.0), "Socket_3": -1, "Socket_4": False}
GROUP_NODES = {
    "Group Input": "NodeGroupInput",
    "Group Output": "NodeGroupOutput",
    "time": "ShaderNodeValue",
    "Math": "ShaderNodeMath",
    "Mix": "ShaderNodeMix",
    "Emission": "ShaderNodeEmission",
    "Add Shader": "ShaderNodeAddShader",
}
GROUP_LINKS = {
    ("Group Input", "Socket_0", "Math", "Value"),
    ("time", "Value", "Math", "Value_001"),
    ("Group Input", "Socket_3", "Math", "Value_002"),
    ("Group Input", "Socket_2", "Mix", "A_Color"),
    ("Group Input", "Socket_1", "Mix", "B_Color"),
    ("Mix", "Result_Color", "Emission", "Color"),
    ("Math", "Value", "Emission", "Strength"),
    ("Emission", "Emission", "Add Shader", "Shader"),
    ("Group Input", "Socket_5", "Add Shader", "Shader_001"),
    ("Add Shader", "Shader", "Group Output", "Socket_6"),
    ("Math", "Value", "Group Output", "Socket_7"),
}
MATERIAL_NODES = {
    "first": "ShaderNodeGroup",
    "second": "ShaderNodeGroup",
    "Material Output": "ShaderNodeOutputMaterial",
    "Image Texture": "ShaderNodeTexImage",
}
MATERIAL_LINKS = {
    ("Image Texture", "Color", "first", "Socket_2"),
    ("first", "Socket_6", "second", "Socket_5"),
    ("second", "Socket_6", "Material Output", "Surface"),
}
PNG = (128 / 255, 64 / 255, 1.0)
problems = []


def same(what, got, want):
    if isinstance(want, tuple):
        ok = len(got) == len(want) and all(abs(g - w) < 1e-5 for g, w in zip(got, want))
        got = tuple(got)
    elif isinstance(want, float):
        ok = abs(got - want) <= max(1e-5, abs(want) * 1e-5)
    else:
        ok = got == want
    if not ok:
        problems.append(f"{what}: got {got!r}, want {want!r}")


def values(what, sockets, want):
    """The sockets of a node by identifier: (name, type, value)."""
    found = {s.identifier: s for s in sockets if s.identifier != "__extend__"}
    same(f"{what} identifiers", list(found), list(want))
    for identifier, (name, idname, value) in want.items():
        socket = found.get(identifier)
        if socket is None:
            continue
        same(f"{what} {identifier} name", socket.name, name)
        same(f"{what} {identifier} type", socket.bl_idname, idname)
        if value is not None:
            same(f"{what} {identifier} value", socket.default_value, value)


def tree(what, tree, nodes, links):
    same(f"{what} nodes", {n.name: n.bl_idname for n in tree.nodes}, nodes)
    got = {(l.from_node.name, l.from_socket.identifier, l.to_node.name, l.to_socket.identifier) for l in tree.links}
    same(f"{what} links", got, links)
    same(f"{what} link count", len(tree.links), len(links))
    same(f"{what} bad links", [l.to_node.name for l in tree.links if not l.is_valid], [])


def check(label):
    group = bpy.data.node_groups["SB Test Group"]
    same(f"{label} groups", [g.name for g in bpy.data.node_groups], ["SB Test Group"])
    same(f"{label} group users", group.users, 2)
    tree(f"{label} group", group, GROUP_NODES, GROUP_LINKS)
    rows = {"INPUT": GROUP_INPUTS, "OUTPUT": GROUP_OUTPUTS}
    for side, want in rows.items():
        items = {i.identifier: i for i in group.interface.items_tree if i.in_out == side}
        same(f"{label} interface {side}", list(items), list(want))
        for identifier, (name, idname, value) in want.items():
            item = items[identifier]
            same(f"{label} interface {identifier}", (item.name, item.socket_type) == (name, idname), True)
            if value is not None:
                same(f"{label} interface {identifier} value", item.default_value, value)
            if idname == "NodeSocketVector":
                same(f"{label} interface {identifier} limits", (item.min_value, item.max_value), (-INF, INF))
                same(f"{label} interface {identifier} dimensions", item.dimensions, 3)
    math, mix = group.nodes["Math"], group.nodes["Mix"]
    same(f"{label} math", (math.operation, math.label) == ("MULTIPLY_ADD", "gain"), True)
    same(f"{label} mix", (mix.data_type, mix.blend_type, mix.clamp_factor) == ("RGBA", "MULTIPLY", True), True)
    same(f"{label} mix factor", mix.inputs["Factor"].default_value, 1.0)
    same(f"{label} active output", group.nodes["Group Output"].is_active_output, True)

    material = bpy.data.materials["SB Test Material"]
    tree(f"{label} material", material.node_tree, MATERIAL_NODES, MATERIAL_LINKS)
    nodes = material.node_tree.nodes
    second = {k: (n, t, SECOND.get(k, v)) for k, (n, t, v) in GROUP_INPUTS.items()}
    for name, inputs in (("first", GROUP_INPUTS), ("second", second)):
        same(f"{label} {name} group", nodes[name].node_tree, group)
        values(f"{label} {name} in", nodes[name].inputs, inputs)
        values(f"{label} {name} out", nodes[name].outputs, GROUP_OUTPUTS)
    image = nodes["Image Texture"].image
    same(f"{label} image", (image.name, tuple(image.size)) == ("SB Tint", (4, 4)), True)
    same(f"{label} output", nodes["Material Output"].is_active_output, True)

    curves = group.animation_data.drivers
    same(f"{label} drivers", [c.data_path for c in curves], ['nodes["time"].outputs[0].default_value'])
    driver = curves[0].driver
    same(f"{label} driver", (driver.type, driver.expression) == ("SCRIPTED", "frame / 24 + missing"), True)
    got = [(v.name, v.type, v.targets[0].context_property, v.targets[0].data_path) for v in driver.variables]
    same(f"{label} variables", got, [
        ("frame", "CONTEXT_PROP", "ACTIVE_SCENE", "frame_current"),
        ("missing", "CONTEXT_PROP", "ACTIVE_SCENE", '["sb_missing"]'),
    ])
    for lamp in ("SB Spot", "SB Panel"):
        nodes = bpy.data.lights[lamp].node_tree.nodes
        same(f"{label} {lamp} surface linked", nodes["Light Output"].inputs[0].is_linked, True)
    render(label, material)


def render(label, material):
    """Frame 48: time = 48 / 24 + 0.5. Emission is Tint * Offset * (Gain * time + Mode), summed."""
    scene = bpy.context.scene
    scene.frame_set(48)
    mesh = bpy.data.meshes.new("Quad")
    mesh.from_pydata([(-9, -9, 0), (9, -9, 0), (9, 9, 0), (-9, 9, 0)], [], [(0, 1, 2, 3)])
    mesh.uv_layers.new(name="UVMap")
    mesh.materials.append(material)
    quad = bpy.data.objects.new("Quad", mesh)
    camera = bpy.data.objects.new("Camera", bpy.data.cameras.new("Camera"))
    camera.location.z = 5
    scene.collection.objects.link(quad)
    scene.collection.objects.link(camera)
    scene.camera = camera
    lights = [o for o in scene.objects if o.type == "LIGHT"]
    for light in lights:
        light.hide_render = True
    bpy.context.view_layer.update()
    evaluated = bpy.data.node_groups["SB Test Group"].evaluated_get(bpy.context.evaluated_depsgraph_get())
    same(f"{label} driven time", evaluated.nodes["time"].outputs[0].default_value, 2.5)

    scene.render.engine, scene.cycles.device = "CYCLES", "CPU"
    scene.cycles.samples, scene.cycles.use_denoising = 1, False
    scene.render.resolution_x = scene.render.resolution_y = 8
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "OPEN_EXR"
    scene.render.filepath = os.path.join(FOLDER, f"render_{TAG}.exr")
    bpy.ops.render.render(write_still=True)
    image = bpy.data.images.load(scene.render.filepath, check_existing=False)
    offset = 4 * (8 * 4 + 4)
    got = tuple(image.pixels[offset : offset + 3])
    first = [p * o * (0.25 * 2.5 + 3) for p, o in zip(PNG, (1.0, 2.0, 3.0))]
    second = [t * o * (0.75 * 2.5 - 1) for t, o in zip((0.4, 0.6, 0.8), (0.5, 0.25, 0.125))]
    want = tuple(a + b for a, b in zip(first, second))
    if any(abs(g - w) > 0.005 * w for g, w in zip(got, want)):
        problems.append(f"{label} render: got {got}, want {want}")
    print(f"{label} render: {tuple(round(g, 4) for g in got)}, computed {tuple(round(w, 4) for w in want)}")


def write_png(path):
    image = bpy.data.images.new("tmp", 4, 4)
    image.pixels[:] = (*PNG, 1.0) * 16
    image.filepath_raw, image.file_format = path, "PNG"
    image.save()


SOURCE = os.path.abspath(sys.argv[sys.argv.index("--") + 1])
TAG = "{}_{}".format(*bpy.app.version)
FOLDER = os.path.dirname(SOURCE)
COPY = os.path.join(FOLDER, f"saved_{TAG}.blend")
# One version makes the image, so versions can run at the same time.
if not os.path.exists(os.path.join(FOLDER, "sb_test.png")):
    write_png(os.path.join(FOLDER, "sb_test.png"))
bpy.ops.wm.open_mainfile(filepath=SOURCE)
bpy.ops.wm.save_as_mainfile(filepath=COPY, copy=True)
check("opened")
bpy.ops.wm.open_mainfile(filepath=COPY)
check("saved")
for problem in problems:
    print("PROBLEM", problem)
print(f"node tree round trip in Blender {bpy.app.version_string}: {len(problems)} problems")
sys.exit(1 if problems else 0)
