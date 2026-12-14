"""Build a package's Z-up environment on the active Blender scene."""

from __future__ import annotations

from typing import TYPE_CHECKING

import bpy

if TYPE_CHECKING:
    from ..manifest import PackageBundle

_SOURCE = "starbreaker_skybox_environment"
_ENVIRONMENT = "StarBreaker Skybox Environment"
_ROTATION = "StarBreaker Skybox Rotation"


def apply_package_world(context: bpy.types.Context, package: PackageBundle) -> None:
    spec = package.scene.world
    if spec is None:
        return
    path = package.resolve_path(spec.environment)
    if path is None or not path.is_file():
        raise FileNotFoundError(f"Skybox environment not found: {spec.environment}")
    image = bpy.data.images.load(str(path), check_existing=True)
    image.colorspace_settings.name = "Linear Rec.709"

    scene = context.scene
    old_world = scene.world
    if old_world is not None and old_world.get(_SOURCE) == spec.environment:
        world = old_world if old_world.users == 1 else old_world.copy()
        texture = world.node_tree.nodes[_ENVIRONMENT]
        image.reload()
        texture.image = image
        world.node_tree.nodes["Background"].inputs["Strength"].default_value = spec.strength
        scene.world = world
        return

    world = bpy.data.worlds.new(f"{package.package_name} Skybox")
    world.use_nodes = True
    world[_SOURCE] = spec.environment
    nodes = world.node_tree.nodes
    links = world.node_tree.links
    background = nodes["Background"]
    coordinates = nodes.new("ShaderNodeTexCoord")
    rotation = nodes.new("ShaderNodeMapping")
    rotation.name = _ROTATION
    rotation.vector_type = "VECTOR"
    texture = nodes.new("ShaderNodeTexEnvironment")
    texture.name = _ENVIRONMENT
    texture.projection = "EQUIRECTANGULAR"
    texture.image = image
    background.inputs["Strength"].default_value = spec.strength

    coordinates.location = (-660, 0)
    rotation.location = (-460, 0)
    texture.location = (-240, 0)
    links.new(coordinates.outputs["Generated"], rotation.inputs["Vector"])
    links.new(rotation.outputs["Vector"], texture.inputs["Vector"])
    links.new(texture.outputs["Color"], background.inputs["Color"])
    scene.world = world
