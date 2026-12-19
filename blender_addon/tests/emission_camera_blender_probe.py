"""Headless Blender probe for the emission of ``SB To Principled`` (run by ``test_emission_camera_blender.py``).

Usage: ``blender -b --factory-startup --python emission_camera_blender_probe.py -- <result.json>``.

A white diffuse floor under an emitter pane that faces it, in a black world with no lamp. The
pane is a ``SB To Principled <type>`` group with a black albedo and a white emission. For each
lighting type and each lighting mode (the scene flag ``SCENE_GAME_MATCH_FLAG_PROP``), two Cycles
renders from a camera between them: looking down, the floor (lit only by the pane's emission);
looking up, the pane itself. Writes the mean linear red of each (WOR-1973: in Game match the
engine's glow casts no light, so the floor stays black while the camera still sees the glow).
Then the floor becomes a white metal (sharp and rough) and is seen in each mode: the camera's
first reflection keeps the glow, as the engine's screen-space reflection does (WOR-2041).
"""

from __future__ import annotations

import json
import math
import sys
import tempfile
from pathlib import Path
from typing import Any

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent)]
from starbreaker_addon.runtime.constants import SCENE_GAME_MATCH_FLAG_PROP  # noqa: E402
from starbreaker_addon.runtime.importer.emission_gate import sync_emission_sampling  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group  # noqa: E402

TYPES = ("standard", "unlit", "glass", "hair_lobes")


def plane(name: str, z: float, rotation_x: float) -> Any:
    bpy.ops.mesh.primitive_plane_add(size=4.0, location=(0.0, 0.0, z), rotation=(rotation_x, 0.0, 0.0))
    material = bpy.data.materials.new(name)
    if material.node_tree is None:  # before Blender 5 a new material has no tree
        material.use_nodes = True
    bpy.context.active_object.data.materials.append(material)
    return material.node_tree


def set_mode(scene: Any, flag: float) -> None:
    """The lighting mode as ``lighting_mode.sync_game_match_flag`` sets it: the flag and the sampling."""
    scene[SCENE_GAME_MATCH_FLAG_PROP] = flag
    sync_emission_sampling(bpy.data.materials, flag == 1.0)


def main() -> None:
    result = Path(sys.argv[sys.argv.index("--") + 1])
    for obj in list(bpy.data.objects):  # the factory scene's cube and lamp
        bpy.data.objects.remove(obj)
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.samples = 32
    scene.cycles.use_denoising = False
    scene.render.resolution_x = scene.render.resolution_y = 4
    scene.render.image_settings.file_format = "OPEN_EXR"
    world = bpy.data.worlds.new("probe")
    if world.node_tree is None:
        world.use_nodes = True
    scene.world = world
    background = next(n for n in world.node_tree.nodes if n.bl_idname == "ShaderNodeBackground")
    background.inputs["Strength"].default_value = 0.0

    floor = plane("floor", 0.0, 0.0)
    floor.nodes.clear()
    diffuse = floor.nodes.new("ShaderNodeBsdfDiffuse")
    diffuse.inputs["Color"].default_value = (1.0, 1.0, 1.0, 1.0)
    floor.links.new(diffuse.outputs[0], floor.nodes.new("ShaderNodeOutputMaterial").inputs[0])

    pane = plane("pane", 1.0, math.pi)  # faces down, at the floor
    bpy.ops.object.camera_add(location=(0.0, 0.0, 0.5))
    scene.camera = bpy.context.active_object
    scene.camera.data.type, scene.camera.data.ortho_scale = "ORTHO", 0.5
    rows: dict[str, dict[str, float]] = {}
    with tempfile.TemporaryDirectory(dir=result.parent) as directory:
        for lighting_type in TYPES:
            pane.nodes.clear()
            group = pane.nodes.new("ShaderNodeGroup")
            group.node_tree = ensure_to_principled_group(lighting_type)
            group.inputs["Albedo"].default_value = (0.0, 0.0, 0.0)
            group.inputs["Emission"].default_value = (1.0, 1.0, 1.0)
            pane.links.new(group.outputs[0], pane.nodes.new("ShaderNodeOutputMaterial").inputs[0])
            for mode, flag in (("game_match", 1.0), ("realistic", 0.0)):
                set_mode(scene, flag)
                for name, rotation_x in (("floor", 0.0), ("pane", math.pi)):
                    scene.camera.rotation_euler = (rotation_x, 0.0, 0.0)
                    scene.render.filepath = str(Path(directory) / f"{lighting_type}_{mode}_{name}.exr")
                    bpy.ops.render.render(write_still=True)
                    image = bpy.data.images.load(scene.render.filepath, check_existing=False)
                    pixels = list(image.pixels)
                    bpy.data.images.remove(image)
                    rows.setdefault(lighting_type, {})[f"{mode}_{name}"] = sum(pixels[0::4]) / (len(pixels) // 4)
        # The last pane (hair_lobes) in a metal floor: its first reflection (WOR-2041).
        mirrors: dict[str, float] = {}
        floor.nodes.clear()
        metal = floor.nodes.new("ShaderNodeBsdfGlossy" if bpy.app.version < (4, 0, 0) else "ShaderNodeBsdfAnisotropic")
        metal.inputs["Color"].default_value = (1.0, 1.0, 1.0, 1.0)
        floor.links.new(metal.outputs[0], floor.nodes.new("ShaderNodeOutputMaterial").inputs[0])
        scene.camera.rotation_euler = (0.0, 0.0, 0.0)
        for roughness in (0.0, 0.3):
            metal.inputs["Roughness"].default_value = roughness
            for mode, flag in (("game_match", 1.0), ("realistic", 0.0)):
                set_mode(scene, flag)
                scene.render.filepath = str(Path(directory) / f"metal_{roughness}_{mode}.exr")
                bpy.ops.render.render(write_still=True)
                image = bpy.data.images.load(scene.render.filepath, check_existing=False)
                pixels = list(image.pixels)
                bpy.data.images.remove(image)
                mirrors[f"{mode}_{roughness}"] = sum(pixels[0::4]) / (len(pixels) // 4)
        # The last pane (hair_lobes) seen in Game match through a clear translated glass pane
        # (``transmission`` 1, the blend share: the camera ray passes as a camera ray), and the
        # glow behind must stay in view.
        glass = plane("glass", 0.75, math.pi)
        glass.nodes.clear()
        group = glass.nodes.new("ShaderNodeGroup")
        group.node_tree = ensure_to_principled_group("glass")
        group.inputs["Albedo"].default_value = (0.0, 0.0, 0.0)
        group.inputs["Reflectance"].default_value = (0.0, 0.0, 0.0)
        group.inputs["Transmission"].default_value = (1.0, 1.0, 1.0)
        glass.links.new(group.outputs[0], glass.nodes.new("ShaderNodeOutputMaterial").inputs[0])
        set_mode(scene, 1.0)
        scene.camera.rotation_euler = (math.pi, 0.0, 0.0)
        scene.render.filepath = str(Path(directory) / "through_glass.exr")
        bpy.ops.render.render(write_still=True)
        image = bpy.data.images.load(scene.render.filepath, check_existing=False)
        pixels = list(image.pixels)
        bpy.data.images.remove(image)
        through_glass = sum(pixels[0::4]) / (len(pixels) // 4)
    result.write_text(json.dumps({"blender": bpy.app.version_string, "rows": rows, "through_glass": through_glass,
                                  "metal_floor": mirrors}), encoding="utf-8")


main()
