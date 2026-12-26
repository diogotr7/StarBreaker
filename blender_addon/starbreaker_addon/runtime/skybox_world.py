"""Build a Z-up skybox environment world on the active Blender scene.

``apply_package_world`` sets a package's own ``world``; ``apply_skybox_world``
sets any skybox world record (a package's, or a system sky of the skybox index);
``scene_needs_package_world`` tells whether a manual refresh must set it (an appended package);
``find_skybox_world`` finds a world built before for the same environment.
"""

from __future__ import annotations

from pathlib import Path
from typing import TYPE_CHECKING

import bpy

from .constants import SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP

if TYPE_CHECKING:
    from ..manifest import PackageBundle, SkyboxWorldRecord

_SOURCE = "starbreaker_skybox_environment"
_ENVIRONMENT = "StarBreaker Skybox Environment"
_ROTATION = "StarBreaker Skybox Rotation"


def apply_package_world(context: bpy.types.Context, package: PackageBundle) -> None:
    spec = package.scene.world
    if spec is None:
        return
    apply_skybox_world(context, spec, package.resolve_path(spec.environment), f"{package.package_name} Skybox")


def scene_needs_package_world(scene: bpy.types.Scene, package: PackageBundle) -> bool:
    """False when the scene has the package's own world, or a system sky that the user chose."""
    spec = package.scene.world
    if spec is None or SCENE_WORLD_BEFORE_SYSTEM_SKY_PROP in scene:
        return False
    return scene.world is None or scene.world.get(_SOURCE) != spec.environment


def find_skybox_world(environment: str) -> bpy.types.World | None:
    """A world built before by ``apply_skybox_world`` for this environment file."""
    return next((world for world in bpy.data.worlds.values() if world.get(_SOURCE) == environment), None)


def apply_skybox_world(
    context: bpy.types.Context,
    spec: SkyboxWorldRecord,
    path: Path | None,
    world_name: str,
) -> bpy.types.World:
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
        return world

    world = bpy.data.worlds.new(world_name)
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
    return world
