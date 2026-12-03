"""``SB To Principled <type>``: the surface values of a translated shader to a Blender shader.

One small hand-made group for each lighting type of the shader graph contract
(``docs/shader-graph-contract.md``, "Surface outputs"). Blender lights the
surface: this group is the add-on's choice of how the game's surface values
go into the Principled BSDF. Types: ``standard``, ``hair`` (the standard content),
``skin`` and ``eye`` (the standard content plus random-walk subsurface; the game
lights the eye with its skin lighting model), ``cloth`` (the standard content plus
sheen: its weight is the graph's cloth amount). The shared part is built once in
``ensure_to_principled_group``; a type adds its own on top (``_TYPE_ADDITIONS``).

Inputs: the surface values, by name (``TO_PRINCIPLED_INPUTS``). A value that a
graph does not give keeps its neutral default: no emission, opaque, drawn, no cloth.
"""

from __future__ import annotations

from typing import Any

import bpy

from ..constants import (
    SKIN_SUBSURFACE_METHOD,
    SKIN_SUBSURFACE_RADIUS,
    SKIN_SUBSURFACE_SCALE,
    SKIN_SUBSURFACE_WEIGHT,
    TO_PRINCIPLED_F0_MAX,
    TO_PRINCIPLED_F0_MIN,
)
from ..node_utils import _input_socket
from ..shader_graph import SURFACE_OUTPUTS
from .graph_emit import PROP_EMITTER_VERSION, SOCKET_TYPES
from .graph_layout import arrange

#: Bumped when the content of a group that exists changes. Adding a type needs no bump (it has no
#: tree yet). Version 2: the ``Cloth`` input (contract version 4).
TO_PRINCIPLED_VERSION = 2
#: Surface output -> input socket of the group, in socket order.
TO_PRINCIPLED_INPUTS = {name: name.title() for name in SURFACE_OUTPUTS}
_NEUTRAL = {"alpha": 1.0, "discard": 0.0, "cloth": 0.0}


def to_principled_name(lighting_type: str) -> str:
    return f"SB To Principled {lighting_type.title()}"


def _add_subsurface(principled: Any, value: dict[str, Any], links: Any) -> None:
    """Skin and eye: random-walk subsurface, with the settings of the hand-made skin shader."""
    _input_socket(principled, "Subsurface Weight", "Subsurface").default_value = SKIN_SUBSURFACE_WEIGHT
    principled.subsurface_method = SKIN_SUBSURFACE_METHOD
    _input_socket(principled, "Subsurface Radius").default_value = SKIN_SUBSURFACE_RADIUS
    _input_socket(principled, "Subsurface Scale").default_value = SKIN_SUBSURFACE_SCALE


def _add_sheen(principled: Any, value: dict[str, Any], links: Any) -> None:
    """Cloth: sheen with the cloth amount as its weight.

    The game's cloth lighting model has its own specular term (an inverted Gaussian
    distribution of the fibres, ``SpecularCloth`` in the shader include ``clothLib``).
    Blender's sheen is the nearest closure. Its tint and roughness keep Blender's defaults.
    """
    links.new(value["cloth"], _input_socket(principled, "Sheen Weight"))


#: Lighting type -> what the type adds to the shared Principled BSDF.
_TYPE_ADDITIONS = {
    "standard": None, "hair": None, "skin": _add_subsurface, "eye": _add_subsurface, "cloth": _add_sheen,
}


def ensure_to_principled_group(lighting_type: str) -> Any:
    if lighting_type not in _TYPE_ADDITIONS:
        raise KeyError(f"lighting type {lighting_type!r} has no SB To Principled group")
    name = to_principled_name(lighting_type)
    tree = bpy.data.node_groups.get(name)
    if tree is not None and tree.get(PROP_EMITTER_VERSION) == TO_PRINCIPLED_VERSION:
        return tree
    if tree is None:
        tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
    else:
        tree.nodes.clear()
        tree.interface.clear()
    for output, socket_name in TO_PRINCIPLED_INPUTS.items():
        item = tree.interface.new_socket(name=socket_name, in_out="INPUT", socket_type=SOCKET_TYPES[SURFACE_OUTPUTS[output]])
        if output in _NEUTRAL:
            item.default_value = _NEUTRAL[output]
    tree.interface.new_socket(name="Shader", in_out="OUTPUT", socket_type="NodeSocketShader")
    nodes, links = tree.nodes, tree.links
    group_input, group_output = nodes.new("NodeGroupInput"), nodes.new("NodeGroupOutput")
    value = {output: group_input.outputs[index] for index, output in enumerate(TO_PRINCIPLED_INPUTS)}

    def math(operation: str, *operands: Any, label: str = "") -> Any:
        node = nodes.new("ShaderNodeMath")
        node.operation, node.use_clamp, node.label = operation, False, label
        for index, operand in enumerate(operands):
            if isinstance(operand, float):
                node.inputs[index].default_value = operand
            else:
                links.new(operand, node.inputs[index])
        return node.outputs[0]

    # The engine's GGX alpha is (1 - smoothness)^2. Cycles squares its roughness input also.
    roughness = math("SUBTRACT", 1.0, value["smoothness"], label="Roughness")
    # Reflectance colour (F0): index of refraction from the largest channel, tint from the ratio.
    separate = nodes.new("ShaderNodeSeparateXYZ")
    links.new(value["reflectance"], separate.inputs[0])
    largest = math("MAXIMUM", math("MAXIMUM", separate.outputs[0], separate.outputs[1]), separate.outputs[2])
    clamp = nodes.new("ShaderNodeClamp")
    links.new(largest, clamp.inputs[0])
    clamp.inputs[1].default_value, clamp.inputs[2].default_value = TO_PRINCIPLED_F0_MIN, TO_PRINCIPLED_F0_MAX
    root = math("SQRT", clamp.outputs[0])
    ior = math("DIVIDE", math("ADD", 1.0, root), math("SUBTRACT", 1.0, root), label="IOR")
    tint = nodes.new("ShaderNodeVectorMath")
    tint.operation, tint.label = "DIVIDE", "Specular Tint"
    links.new(value["reflectance"], tint.inputs[0])
    links.new(clamp.outputs[0], tint.inputs[1])
    opacity = math("MULTIPLY", value["alpha"], math("SUBTRACT", 1.0, value["discard"]), label="Opacity")

    principled = nodes.new("ShaderNodeBsdfPrincipled")
    for socket_name, source in (
        ("Base Color", value["albedo"]),
        ("Roughness", roughness),
        ("IOR", ior),
        ("Specular Tint", tint.outputs[0]),
        ("Normal", value["normal"]),
        ("Emission Color", value["emission"]),
        ("Alpha", opacity),
    ):
        links.new(source, _input_socket(principled, socket_name))
    _input_socket(principled, "Emission Strength").default_value = 1.0
    links.new(principled.outputs[0], group_output.inputs[0])
    addition = _TYPE_ADDITIONS[lighting_type]
    if addition is not None:
        addition(principled, value, links)
    arrange(tree)
    tree[PROP_EMITTER_VERSION] = TO_PRINCIPLED_VERSION
    return tree

