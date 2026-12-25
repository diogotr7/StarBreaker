"""The decal tangent frame of a relief POM host clone, from the game's vertex tangents (WOR-2618).

The game builds a decal's tangent frame from the tangents stored on its vertices. Blender's
``Tangent`` node and tangent-space ``Normal Map`` node on ``UVMap`` make it with MikkTSpace
from the faces around each vertex instead. On a POM strip whose half-float decal UVs give
zero UV area, and at the vertices the exporter's host cut adds, that tangent is undefined, so
the decal normal and the POM UV frame kink. The exporter writes the game tangent as the corner
layer ``starbreaker_decal_tangent`` (``docs/decomposed-export-contract.md``, "Decal host
split"): object-space axis in xyz, bitangent sign ``w`` with the game bitangent
``w * cross(N, T)`` along rising game V. Blender's V runs the other way
(``detail_utils.py``), so Blender's bitangent is ``-w * cross(N, T)``.

``game_tangent_group(tree)`` gives the shared copy of a decal node group (suffix
``GAME_TANGENT_GROUP_SUFFIX``) whose frame reads come from ``frame_group()``; the copy
follows its source as the host-layer copy does (``layer_group_copy.py``).
``use_game_tangent(tree, node)`` replaces one frame read in ``tree``. The frame group gives
what the replaced node gave, in the same space and with the same back-face behaviour:

- ``Tangent``: ``cross(N, normalize(cross(T, N)))``, ``T`` the layer axis in world space;
- ``Normal``: ``normalize(c.x T + c.y B + c.z N)``, ``c = 2 * Color - 1``, ``B = -w cross(N, T)``,
  then ``Strength`` as Blender applies it.

``N`` is the shading normal, which Blender turns to the viewer on a back face, as the replaced
nodes do. A mesh with no game tangent stream has no layer (its corners read 0): there the
group gives the MikkTSpace frame, the only frame that mesh has.
"""

from __future__ import annotations

from typing import Any

import bpy

from ..node_utils import new_node
from .graph_emit import UV_LAYERS
from .layer_group_copy import layer_group_copy
from .shared_groups import group_base_name, tree_to_rebuild

#: The exporter's corner layer with the game tangent (xyz) and bitangent sign (w).
GAME_TANGENT_LAYER = "starbreaker_decal_tangent"
#: Suffix of a node group copy whose decal frame reads the game tangent.
GAME_TANGENT_GROUP_SUFFIX = " (game tangent)"
#: The shared group that makes the decal frame from ``GAME_TANGENT_LAYER``.
FRAME_GROUP_NAME = "SB Decal Game Tangent Frame"
_FRAME_GROUP_VERSION = 1
_PROP_FRAME_VERSION = "starbreaker_game_tangent_frame_version"
_FRAME_UV = UV_LAYERS["uv"]


def reads_frame(node: Any) -> bool:
    """Whether ``node`` makes the decal frame with MikkTSpace on the decal's UV map."""
    if getattr(node, "uv_map", None) not in (_FRAME_UV, ""):
        return False
    if node.bl_idname == "ShaderNodeTangent":
        return node.direction_type == "UV_MAP"
    if node.bl_idname == "ShaderNodeNormalMap":
        return node.space == "TANGENT"
    return False


def _tree_reads_frame(tree: Any, seen: set[str] | None = None) -> bool:
    seen = set() if seen is None else seen
    if tree.name in seen or group_base_name(tree.name) == FRAME_GROUP_NAME:
        return False
    seen.add(tree.name)
    for node in tree.nodes:
        if reads_frame(node):
            return True
        group = getattr(node, "node_tree", None) if node.bl_idname == "ShaderNodeGroup" else None
        if group is not None and _tree_reads_frame(group, seen):
            return True
    return False


def _math(tree: Any, operation: str, *inputs: Any, label: str = "", vector: bool = True) -> Any:
    node = tree.nodes.new("ShaderNodeVectorMath" if vector else "ShaderNodeMath")
    node.operation, node.label = operation, label
    slots = [node.inputs[i] for i in ((0, 3) if vector and operation == "SCALE" else (0, 1, 2))]
    for socket, value in zip(slots, inputs):
        if hasattr(value, "is_output"):
            tree.links.new(value, socket)
        else:
            socket.default_value = value
    return node.outputs["Value" if operation in ("LENGTH", "DOT_PRODUCT") or not vector else "Vector"]


def _mix(tree: Any, factor: Any, a: Any, b: Any, label: str) -> Any:
    node = new_node(tree.nodes, "ShaderNodeMix")
    node.data_type, node.factor_mode, node.label = "VECTOR", "UNIFORM", label
    tree.links.new(factor, node.inputs[0])
    tree.links.new(a, node.inputs[4])
    tree.links.new(b, node.inputs[5])
    return node.outputs[1]


def _fill_frame_group(tree: Any) -> None:
    tree.interface.new_socket(name="Color", in_out="INPUT", socket_type="NodeSocketColor")
    tree.interface.new_socket(name="Strength", in_out="INPUT", socket_type="NodeSocketFloat")
    tree.interface.new_socket(name="Tangent", in_out="OUTPUT", socket_type="NodeSocketVector")
    tree.interface.new_socket(name="Normal", in_out="OUTPUT", socket_type="NodeSocketVector")
    nodes = tree.nodes
    inputs, outputs = nodes.new("NodeGroupInput"), nodes.new("NodeGroupOutput")
    geometry = nodes.new("ShaderNodeNewGeometry")
    normal = geometry.outputs["Normal"]
    layer = nodes.new("ShaderNodeAttribute")
    layer.attribute_type, layer.attribute_name, layer.label = "GEOMETRY", GAME_TANGENT_LAYER, "Game tangent"
    world = nodes.new("ShaderNodeVectorTransform")
    world.vector_type, world.convert_from, world.convert_to = "VECTOR", "OBJECT", "WORLD"
    tree.links.new(layer.outputs["Vector"], world.inputs["Vector"])
    has = _math(tree, "GREATER_THAN", _math(tree, "LENGTH", layer.outputs["Vector"]), 0.0, label="Has game tangent", vector=False)
    # The game frame.
    side = _math(tree, "NORMALIZE", _math(tree, "CROSS_PRODUCT", world.outputs["Vector"], normal))
    tangent = _math(tree, "CROSS_PRODUCT", normal, side, label="Game tangent, world")
    sign = _math(tree, "MULTIPLY", layer.outputs["Alpha"], -1.0, label="Blender V: -w", vector=False)
    bitangent = _math(tree, "SCALE", _math(tree, "CROSS_PRODUCT", normal, tangent), sign, label="Game bitangent")
    c = nodes.new("ShaderNodeSeparateXYZ")
    tree.links.new(_math(tree, "MULTIPLY_ADD", inputs.outputs["Color"], (2.0, 2.0, 2.0), (-1.0, -1.0, -1.0)), c.inputs[0])
    mapped = _math(tree, "SCALE", tangent, c.outputs["X"])
    mapped = _math(tree, "ADD", mapped, _math(tree, "SCALE", bitangent, c.outputs["Y"]))
    mapped = _math(tree, "NORMALIZE", _math(tree, "ADD", mapped, _math(tree, "SCALE", normal, c.outputs["Z"])))
    strength = _math(tree, "SCALE", _math(tree, "SUBTRACT", mapped, normal), inputs.outputs["Strength"])
    game_normal = _math(tree, "NORMALIZE", _math(tree, "ADD", normal, strength), label="Game normal map")
    # The MikkTSpace frame, for a mesh with no game tangent stream.
    mikk_tangent = nodes.new("ShaderNodeTangent")
    mikk_tangent.direction_type, mikk_tangent.uv_map = "UV_MAP", _FRAME_UV
    mikk_normal = nodes.new("ShaderNodeNormalMap")
    mikk_normal.space, mikk_normal.uv_map = "TANGENT", _FRAME_UV
    tree.links.new(inputs.outputs["Color"], mikk_normal.inputs["Color"])
    tree.links.new(inputs.outputs["Strength"], mikk_normal.inputs["Strength"])
    tree.links.new(_mix(tree, has, mikk_tangent.outputs[0], tangent, "Tangent"), outputs.inputs["Tangent"])
    tree.links.new(_mix(tree, has, mikk_normal.outputs[0], game_normal, "Normal"), outputs.inputs["Normal"])


def frame_group() -> Any:
    """The shared frame group, built again when its version is not current."""
    tree = bpy.data.node_groups.get(FRAME_GROUP_NAME)
    if tree is not None and tree.get(_PROP_FRAME_VERSION) == _FRAME_GROUP_VERSION:
        return tree
    tree = tree_to_rebuild(tree)
    if tree is None:
        tree = bpy.data.node_groups.new(FRAME_GROUP_NAME, "ShaderNodeTree")
    else:
        tree.nodes.clear()
        tree.interface.clear()
    _fill_frame_group(tree)
    tree[_PROP_FRAME_VERSION] = _FRAME_GROUP_VERSION
    return tree


def use_game_tangent(tree: Any, node: Any) -> None:
    """Replace ``node`` (a frame read, or a group holding one) with its game-tangent form."""
    if node.bl_idname == "ShaderNodeGroup" and getattr(node, "node_tree", None) is not None:
        node.node_tree = game_tangent_group(node.node_tree)
        return
    if not reads_frame(node):
        return
    frame = tree.nodes.new("ShaderNodeGroup")
    frame.node_tree = frame_group()
    frame.label, frame.location, frame.parent = node.label or "Game tangent frame", node.location, node.parent
    if node.bl_idname == "ShaderNodeNormalMap":
        for name in ("Color", "Strength"):
            source = node.inputs[name]
            if source.links:
                tree.links.new(source.links[0].from_socket, frame.inputs[name])
            else:
                frame.inputs[name].default_value = source.default_value
        out = frame.outputs["Normal"]
    else:
        out = frame.outputs["Tangent"]
    for link in list(node.outputs[0].links):
        tree.links.new(out, link.to_socket)
    tree.nodes.remove(node)


def game_tangent_group(tree: Any) -> Any:
    """``tree``, or its shared copy whose decal frame reads the game tangent."""
    return layer_group_copy(tree, GAME_TANGENT_GROUP_SUFFIX, _tree_reads_frame, use_game_tangent)
