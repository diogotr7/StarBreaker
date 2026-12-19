"""Headless Blender probe for ``SB To Principled Glass`` (run by ``test_translated_glass.py``).

Usage: ``blender -b --factory-startup --python translated_glass_blender_probe.py -- <result.json>``.

A square pane with the glass group under an orthographic camera that looks straight
down, in front of a plain world colour. Each case sets the group's inputs, renders a
4x4 image in Cycles and writes the mean linear colour. The test compares it with the
picture of the game's forward pass: ``(transmission + refraction) * behind + emission +
specular_weight * F0 * reflection`` at normal incidence (a ray at normal incidence is not bent). A second pane behind the first
checks the view through a pane: a refracted view sees the next pane's tint (the engine's
refraction reads a back buffer that already holds the glass behind, WOR-2420); a view through
the blend share stays a camera ray and sees it too (the blends compound).
"""

from __future__ import annotations

import json
import sys
import tempfile
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent)]
from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group  # noqa: E402

WORLD = (0.8, 0.6, 0.4)
NEUTRAL = {
    "Albedo": (0.0, 0.0, 0.0), "Normal": (0.0, 0.0, 1.0), "Smoothness": 1.0, "Reflectance": (0.0, 0.0, 0.0),
    "Specular Weight": (0.0, 0.0, 0.0), "Transmission": (0.0, 0.0, 0.0), "Refraction": (0.0, 0.0, 0.0),
    "Emission": (0.0, 0.0, 0.0),
}
#: Case -> (group inputs of the front pane, inputs of a second pane behind it or None).
CASES = {
    "transmission": ({"Transmission": (0.5, 0.25, 1.0)}, None),
    "refraction": ({"Refraction": (0.5, 0.25, 1.0)}, None),
    "emission": ({"Emission": (0.1, 0.2, 0.3)}, None),
    "specular": ({"Reflectance": (0.04, 0.04, 0.04), "Specular Weight": (1.0, 1.0, 1.0)}, None),
    "stacked": ({"Transmission": (0.5, 0.5, 0.5)}, {"Transmission": (0.5, 0.5, 0.5)}),
    "stacked_refraction": ({"Refraction": (0.5, 0.5, 0.5)}, {"Refraction": (0.5, 0.5, 0.5)}),
}


def pane(z: float) -> bpy.types.Node:
    bpy.ops.mesh.primitive_plane_add(size=2.0, location=(0.0, 0.0, z))
    material = bpy.data.materials.new(f"glass {z}")
    if material.node_tree is None:  # before Blender 5 a new material has no tree
        material.use_nodes = True
    tree = material.node_tree
    tree.nodes.clear()
    group = tree.nodes.new("ShaderNodeGroup")
    group.node_tree = ensure_to_principled_group("glass")
    tree.links.new(group.outputs[0], tree.nodes.new("ShaderNodeOutputMaterial").inputs[0])
    bpy.context.active_object.data.materials.append(material)
    return group


def main() -> None:
    result = Path(sys.argv[sys.argv.index("--") + 1])
    for obj in list(bpy.data.objects):  # the factory scene's cube would hide the pane
        bpy.data.objects.remove(obj)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.samples = 16
    scene.cycles.use_denoising = False
    scene.render.resolution_x = scene.render.resolution_y = 4
    scene.render.image_settings.file_format = "OPEN_EXR"
    world = bpy.data.worlds.new("probe")
    if world.node_tree is None:
        world.use_nodes = True
    scene.world = world
    background = next(n for n in world.node_tree.nodes if n.bl_idname == "ShaderNodeBackground")
    background.inputs[0].default_value = (*WORLD, 1.0)
    front, back = pane(0.0), pane(-0.5)
    # Off the panes' diagonals: a refracted ray that starts on the edge of the plane's two
    # triangles hits the other triangle of the same pane and sees the glass a second time, since
    # a view through glass sees glass (WOR-2420). On the centre it cost 1/64 of the refraction (WOR-2639).
    bpy.ops.object.camera_add(location=(0.6, 0.0, 3.0), rotation=(0.0, 0.0, 0.0))
    scene.camera = bpy.context.active_object
    scene.camera.data.type, scene.camera.data.ortho_scale = "ORTHO", 0.5
    rows = {}
    with tempfile.TemporaryDirectory(dir=result.parent) as directory:
        for name, (front_values, back_values) in CASES.items():
            for group, values in ((front, front_values), (back, back_values)):
                for socket, value in {**NEUTRAL, **(values or {"Transmission": (1.0, 1.0, 1.0)})}.items():
                    group.inputs[socket].default_value = value
            scene.render.filepath = str(Path(directory) / f"{name}.exr")
            bpy.ops.render.render(write_still=True)
            image = bpy.data.images.load(scene.render.filepath, check_existing=False)
            pixels = list(image.pixels)
            bpy.data.images.remove(image)
            count = len(pixels) // 4
            rows[name] = [sum(pixels[channel::4]) / count for channel in range(3)]
    result.write_text(json.dumps({"blender": bpy.app.version_string, "world": WORLD, "rows": rows}), encoding="utf-8")


main()
