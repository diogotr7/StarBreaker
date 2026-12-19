"""Fill Light (Lighting settings, WOR-2622): a bright disc in the scene world's nodes.

``sync_fill_light`` adds, updates or removes a few nodes in the active world: a
disc of ``FILL_LIGHT_DISC_DEGREES`` around the direction toward the light, added
to whatever already feeds the World Output. Camera rays do not see the disc, so
the background looks the same; it lights and reflects in the scene only.
The direction uses the Star Lamp ball convention (``system_sky.lit_side``). The
strength is irradiance (W/m²), like a sun lamp: the disc radiance is the strength
over the disc's solid angle. Removing the light links the old surface back.
A world change (System Sky) can drop the nodes: the panel calls this again after it.
"""

from __future__ import annotations

import math

import bpy

from .constants import FILL_LIGHT_DISC_DEGREES
from .system_sky import lit_side

FILL_NODE_PREFIX = "StarBreaker Fill Light"
FILL_WORLD_NAME = "StarBreaker Fill Light World"  # only when the scene has no world

# node key -> (bl_idname, operation)
_NODES = {
    "Coordinates": ("ShaderNodeTexCoord", None),
    "Ray": ("ShaderNodeVectorMath", "NORMALIZE"),
    "Facing": ("ShaderNodeVectorMath", "DOT_PRODUCT"),
    "Inside": ("ShaderNodeMath", "GREATER_THAN"),
    "Light Path": ("ShaderNodeLightPath", None),
    "Hidden": ("ShaderNodeMath", "SUBTRACT"),
    "Radiance": ("ShaderNodeMath", "MULTIPLY"),
    "Disc": ("ShaderNodeBackground", None),
    "Add": ("ShaderNodeAddShader", None),
}


def node_name(key: str) -> str:
    return f"{FILL_NODE_PREFIX} {key}"


def disc_cos_half_angle() -> float:
    return math.cos(math.radians(FILL_LIGHT_DISC_DEGREES) / 2.0)


def disc_radiance(strength: float) -> float:
    """Radiance of the disc that gives ``strength`` W/m² of irradiance facing it."""
    solid_angle = 2.0 * math.pi * (1.0 - disc_cos_half_angle())
    return strength / solid_angle


def _world_output(tree):
    outputs = [node for node in tree.nodes if node.bl_idname == "ShaderNodeOutputWorld"]
    active = [node for node in outputs if node.is_active_output]
    if active:
        return active[0]
    if outputs:
        return outputs[0]
    return tree.nodes.new("ShaderNodeOutputWorld")


def _build(tree) -> dict:
    nodes = {}
    for key, (idname, operation) in _NODES.items():
        node = tree.nodes.get(node_name(key))
        if node is None:
            node = tree.nodes.new(idname)
            node.name = node_name(key)
            node.label = node.name
            if operation is not None:
                node.operation = operation
        nodes[key] = node
    links = tree.links
    links.new(nodes["Coordinates"].outputs["Generated"], nodes["Ray"].inputs[0])  # the ray direction
    links.new(nodes["Ray"].outputs["Vector"], nodes["Facing"].inputs[0])
    links.new(nodes["Facing"].outputs["Value"], nodes["Inside"].inputs[0])
    # Inside minus Is Camera Ray, clamped to 0..1: 1 only inside the disc on a non-camera ray.
    nodes["Hidden"].use_clamp = True
    links.new(nodes["Inside"].outputs["Value"], nodes["Hidden"].inputs[0])
    links.new(nodes["Light Path"].outputs["Is Camera Ray"], nodes["Hidden"].inputs[1])
    links.new(nodes["Hidden"].outputs["Value"], nodes["Radiance"].inputs[0])
    links.new(nodes["Radiance"].outputs["Value"], nodes["Disc"].inputs["Strength"])
    links.new(nodes["Disc"].outputs["Background"], nodes["Add"].inputs[1])
    return nodes


def _remove(tree, output) -> None:
    add = tree.nodes.get(node_name("Add"))
    if add is None:
        return
    first = add.inputs[0]
    source = first.links[0].from_socket if first.is_linked else None
    for key in _NODES:
        node = tree.nodes.get(node_name(key))
        if node is not None:
            tree.nodes.remove(node)
    if source is not None:
        tree.links.new(source, output.inputs["Surface"])


def sync_fill_light(
    scene: bpy.types.Scene,
    enabled: bool,
    strength: float,
    direction: tuple[float, float, float],
    color: tuple[float, float, float],
) -> None:
    """Create, update or remove the Fill Light disc in the scene world's nodes."""
    toward = lit_side(tuple(direction)) if enabled else None  # a zero vector raises before any change
    world = scene.world
    if world is None:
        if not enabled:
            return
        world = bpy.data.worlds.new(FILL_WORLD_NAME)
        scene.world = world
    world.use_nodes = True
    tree = world.node_tree
    output = _world_output(tree)
    if not enabled:
        _remove(tree, output)
        return
    nodes = _build(tree)
    surface = output.inputs["Surface"]
    if surface.is_linked and surface.links[0].from_node != nodes["Add"]:
        # The world's own surface (or a rebuilt one after a sky change) goes under the disc.
        tree.links.new(surface.links[0].from_socket, nodes["Add"].inputs[0])
    tree.links.new(nodes["Add"].outputs["Shader"], surface)
    nodes["Facing"].inputs[1].default_value = toward
    nodes["Inside"].inputs[1].default_value = disc_cos_half_angle()
    nodes["Radiance"].inputs[1].default_value = disc_radiance(strength)
    nodes["Disc"].inputs["Color"].default_value = (*tuple(color), 1.0)
