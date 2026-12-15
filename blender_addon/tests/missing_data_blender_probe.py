"""Headless Blender probe for ``SB_MissingData`` (run by ``test_missing_data_blender.py``).

Usage: ``blender -b --factory-startup --python missing_data_blender_probe.py -- <result.json>``.

A white diffuse floor under a marker pane that faces it, in a black world with no
lamp. Two Cycles renders from a camera between them: looking down, the floor (lit
only by whatever the marker emits); looking up, the marker itself. Writes the mean
linear colour of each (WOR-1415: the marker must show the camera, not light the scene).
"""

from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent)]
from starbreaker_addon.runtime.importer.missing_data import _ensure_missing_data_group  # noqa: E402


def plane(name: str, z: float, rotation_x: float, build) -> None:
    bpy.ops.mesh.primitive_plane_add(size=4.0, location=(0.0, 0.0, z), rotation=(rotation_x, 0.0, 0.0))
    material = bpy.data.materials.new(name)
    if material.node_tree is None:  # before Blender 5 a new material has no tree
        material.use_nodes = True
    tree = material.node_tree
    tree.nodes.clear()
    tree.links.new(build(tree).outputs[0], tree.nodes.new("ShaderNodeOutputMaterial").inputs[0])
    bpy.context.active_object.data.materials.append(material)


def marker(tree):
    group = tree.nodes.new("ShaderNodeGroup")
    group.node_tree = _ensure_missing_data_group()
    return group


def floor(tree):
    diffuse = tree.nodes.new("ShaderNodeBsdfDiffuse")
    diffuse.inputs["Color"].default_value = (1.0, 1.0, 1.0, 1.0)
    return diffuse


def main() -> None:
    result = Path(sys.argv[sys.argv.index("--") + 1])
    for obj in list(bpy.data.objects):  # the factory scene's cube and lamp
        bpy.data.objects.remove(obj)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.samples = 32
    scene.cycles.use_denoising = False  # measured pixel values, not a picture: the render rule's data exception
    scene.render.resolution_x = scene.render.resolution_y = 4
    scene.render.image_settings.file_format = "OPEN_EXR"
    world = bpy.data.worlds.new("probe")
    if world.node_tree is None:
        world.use_nodes = True
    scene.world = world
    background = next(n for n in world.node_tree.nodes if n.bl_idname == "ShaderNodeBackground")
    background.inputs["Strength"].default_value = 0.0
    plane("floor", 0.0, 0.0, floor)
    plane("marker", 1.0, math.pi, marker)  # faces down, at the floor
    bpy.ops.object.camera_add(location=(0.0, 0.0, 0.5))
    scene.camera = bpy.context.active_object
    scene.camera.data.type, scene.camera.data.ortho_scale = "ORTHO", 0.5
    rows = {}
    with tempfile.TemporaryDirectory(dir=result.parent) as directory:
        for name, rotation_x in (("floor", 0.0), ("marker", math.pi)):
            scene.camera.rotation_euler = (rotation_x, 0.0, 0.0)
            scene.render.filepath = str(Path(directory) / f"{name}.exr")
            bpy.ops.render.render(write_still=True)
            image = bpy.data.images.load(scene.render.filepath, check_existing=False)
            pixels = list(image.pixels)
            bpy.data.images.remove(image)
            count = len(pixels) // 4
            rows[name] = [sum(pixels[channel::4]) / count for channel in range(3)]
    result.write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows}), encoding="utf-8")


main()
