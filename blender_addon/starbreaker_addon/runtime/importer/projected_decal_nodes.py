"""Shared node groups of the authored projected decals (WOR-1065).

``SB Projected Decal`` composes one projector onto the surface values that go into
``SB To Principled <type>`` (Albedo, Normal, Smoothness, Reflectance), as the game's
``Decal`` pass blends into the G-buffer (``docs/retirement/projector-composition.md``):
clip to the unit cube, attenuation, ``opacity = MatDifColor.a * instance * attenuation *
decal alpha * inside``, the blend modes, then one alpha blend per target with its own
weight. ``runtime/projected_decal_blend.compose`` is its reference.

``SB Projected Decal Layer`` turns the decal texels into the layer values: albedo times
``Diffuse``, the world normal ``R * (nx, -ny, nz)`` of the unpacked normal texel,
smoothness times ``MatSpecColor.a``, reflectance the luminance of the specular colour.

Both groups are built once and carry a version (``PROP_EMITTER_VERSION``, as
``to_principled.py``): a group of another version is built again in place.
"""

from __future__ import annotations

from typing import Any

import bpy

from ..node_utils import new_node
from ..projected_decal_blend import LUMINANCE_WEIGHTS, OVERLAY_APPROX_MID, RECONSTRUCT_EPSILON
from .graph_emit import PROP_EMITTER_VERSION, set_interface, stale_tree
from .graph_layout import arrange

PROJECTED_DECAL_GROUP = "SB Projected Decal"
PROJECTED_DECAL_LAYER_GROUP = "SB Projected Decal Layer"
#: The receiver values in and out, passed through: each projector's chain group is a copy
#: of it (WOR-1630; a copy keeps the interface, which is slow to make again).
PROJECTED_DECAL_CHAIN_GROUP = "SB Projected Decal Chain"
#: Bumped when the content of a group changes.
PROJECTED_DECAL_VERSION = 1
PROJECTED_DECAL_LAYER_VERSION = 2
PROJECTED_DECAL_CHAIN_VERSION = 1

#: The receiver values, as the inputs of ``SB To Principled``: (socket, type).
RECEIVER_SOCKETS = (("Albedo", "NodeSocketVector"), ("Normal", "NodeSocketVector"),
                    ("Smoothness", "NodeSocketFloat"), ("Reflectance", "NodeSocketVector"))
_COMPOSE_INPUTS = RECEIVER_SOCKETS + (
    ("Projector Local", "NodeSocketVector"), ("Projector Z", "NodeSocketVector"),
    ("Decal Albedo", "NodeSocketVector"), ("Decal Alpha", "NodeSocketFloat"), ("Decal Normal", "NodeSocketVector"),
    ("Decal Smoothness", "NodeSocketFloat"), ("Decal Reflectance", "NodeSocketFloat"),
    ("Alpha Falloff", "NodeSocketFloat"), ("Angle Fade Threshold", "NodeSocketFloat"),
    ("Material Opacity", "NodeSocketFloat"), ("Instance Opacity", "NodeSocketFloat"),
    ("Color Blend Factor", "NodeSocketFloat"), ("Normal Blend Factor", "NodeSocketFloat"),
    ("Glossy Specular Blend Factor", "NodeSocketFloat"), ("Albedo Blend Mode", "NodeSocketFloat"),
    ("Normal Blend Mode", "NodeSocketFloat"), ("Spec Gloss Blend Mode", "NodeSocketFloat"),
)
_COMPOSE_OUTPUTS = RECEIVER_SOCKETS + (("Opacity", "NodeSocketFloat"),)
_LAYER_INPUTS = (
    ("Base Color", "NodeSocketColor"), ("Base Alpha", "NodeSocketFloat"), ("Normal Texel", "NodeSocketColor"),
    ("Smoothness Texel", "NodeSocketFloat"), ("Specular Texel", "NodeSocketColor"), ("Opacity Texel", "NodeSocketFloat"),
    ("Diffuse", "NodeSocketVector"), ("Specular", "NodeSocketVector"), ("Gloss", "NodeSocketFloat"),
    ("Projector X", "NodeSocketVector"), ("Projector Y", "NodeSocketVector"), ("Projector Z", "NodeSocketVector"),
)
_LAYER_OUTPUTS = (("Albedo", "NodeSocketVector"), ("Alpha", "NodeSocketFloat"), ("Normal", "NodeSocketVector"),
                  ("Smoothness", "NodeSocketFloat"), ("Reflectance", "NodeSocketFloat"))
#: Neutral defaults of the layer inputs that a decal may not have: a flat normal texel
#: (it decodes to the projector's Z), white specular and opacity maps.
_LAYER_DEFAULTS = {"Normal Texel": (0.5, 0.5, 1.0, 1.0), "Specular Texel": (1.0, 1.0, 1.0, 1.0),
                   "Opacity Texel": 1.0, "Smoothness Texel": 1.0, "Base Alpha": 1.0}


class _Body:
    """Node helpers inside one group tree."""

    def __init__(self, tree: Any) -> None:
        self.nodes, self.links = tree.nodes, tree.links

    def _feed(self, socket: Any, operand: Any) -> None:
        if isinstance(operand, (int, float)):
            socket.default_value = float(operand)
        elif isinstance(operand, tuple):
            socket.default_value = operand
        else:
            self.links.new(operand, socket)

    def math(self, operation: str, *operands: Any, clamp: bool = False) -> Any:
        node = self.nodes.new("ShaderNodeMath")
        node.operation, node.use_clamp = operation, clamp
        for index, operand in enumerate(operands):
            self._feed(node.inputs[index], operand)
        return node.outputs[0]

    def vmath(self, operation: str, *operands: Any) -> Any:
        node = self.nodes.new("ShaderNodeVectorMath")
        node.operation = operation
        slots = (0, 3) if operation == "SCALE" else (0, 1, 2)
        for index, operand in zip(slots, operands):
            self._feed(node.inputs[index], operand)
        return node.outputs[1] if operation in ("DOT_PRODUCT", "LENGTH") else node.outputs[0]

    def separate(self, vector: Any) -> tuple[Any, Any, Any]:
        node = self.nodes.new("ShaderNodeSeparateXYZ")
        self.links.new(vector, node.inputs[0])
        return node.outputs[0], node.outputs[1], node.outputs[2]

    def combine(self, x: Any, y: Any, z: Any) -> Any:
        node = self.nodes.new("ShaderNodeCombineXYZ")
        for index, operand in enumerate((x, y, z)):
            self._feed(node.inputs[index], operand)
        return node.outputs[0]

    def mix_float(self, factor: Any, a: Any, b: Any) -> Any:
        """``a + (b - a) * factor``."""
        return self.math("MULTIPLY_ADD", self.math("SUBTRACT", b, a), factor, a)

    def mix_vector(self, factor: Any, a: Any, b: Any) -> Any:
        node = new_node(self.nodes, "ShaderNodeMix")
        node.data_type, node.factor_mode, node.clamp_factor = "VECTOR", "UNIFORM", False
        self._feed(node.inputs[0], factor)
        self._feed(node.inputs[4], a)
        self._feed(node.inputs[5], b)
        return node.outputs[1]

    def is_mode(self, mode: Any, value: int) -> Any:
        return self.math("COMPARE", mode, float(value), 0.5)

    def overlay_approx(self, a: Any, b: Any) -> Any:
        """``OverlayBlendApprox`` of two scalars."""
        x = OVERLAY_APPROX_MID
        z = 1.0 / (1.0 - x)
        sa, sb = self.math("SQRT", a), self.math("SQRT", b)
        ab = self.math("MULTIPLY", sa, sb)
        low = self.math("DIVIDE", ab, x)
        high = self.math("SUBTRACT", self.math("MULTIPLY", self.math("SUBTRACT", self.math("ADD", sa, sb), ab), z), z - 1.0)
        result = self.mix_float(self.math("LESS_THAN", sa, x), high, low)
        return self.math("MULTIPLY", result, result)

    def overlay_approx_vector(self, a: Any, b: Any) -> Any:
        return self.combine(*(self.overlay_approx(p, q) for p, q in zip(self.separate(a), self.separate(b))))

    def overlay(self, a: Any, b: Any) -> Any:
        """``OverlayBlend``: ``a < 0.5 ? 2ab : 2a + 2b - 2ab - 1``."""
        ab2 = self.math("MULTIPLY", self.math("MULTIPLY", a, b), 2.0)
        high = self.math("SUBTRACT", self.math("SUBTRACT", self.math("MULTIPLY", self.math("ADD", a, b), 2.0), ab2), 1.0)
        return self.mix_float(self.math("LESS_THAN", a, 0.5), high, ab2)

    def max_abs_encoded(self, normal: Any) -> Any:
        x, y, z = self.separate(normal)
        largest = self.math("MAXIMUM", self.math("MAXIMUM", self.math("ABSOLUTE", x), self.math("ABSOLUTE", y)), self.math("ABSOLUTE", z))
        return self.vmath("SCALE", normal, self.math("DIVIDE", 1.0, largest))


def _group(name: str, version: int, inputs: tuple, outputs: tuple, defaults: dict[str, Any], fill: Any) -> Any:
    tree = bpy.data.node_groups.get(name)
    if tree is not None and tree.get(PROP_EMITTER_VERSION) == version:
        return tree
    interface = (
        *(("INPUT", socket_name, socket_type) for socket_name, socket_type in inputs),
        *(("OUTPUT", socket_name, socket_type) for socket_name, socket_type in outputs),
    )
    tree = stale_tree(name, interface)
    if tree is None:
        tree = bpy.data.node_groups.new(name, "ShaderNodeTree")
    else:  # stale: new content; an unchanged interface keeps its users' links (WOR-2168)
        tree.nodes.clear()
    set_interface(tree, interface)
    # A kept input keeps its old default unless it is listed here.
    items = {item.name: item for item in tree.interface.items_tree if getattr(item, "in_out", "") == "INPUT"}
    for socket_name, default in defaults.items():
        items[socket_name].default_value = default
    group_input, group_output = tree.nodes.new("NodeGroupInput"), tree.nodes.new("NodeGroupOutput")
    body = _Body(tree)
    value = {socket_name: group_input.outputs[socket_name] for socket_name, _ in inputs}
    for socket_name, socket in fill(body, value).items():
        tree.links.new(socket, group_output.inputs[socket_name])
    arrange(tree)
    tree[PROP_EMITTER_VERSION] = version
    return tree


def _compose(b: _Body, v: dict[str, Any]) -> dict[str, Any]:
    x, y, z = b.separate(v["Projector Local"])
    # Inside the unit cube <=> u, v, w in [0, 1].
    reach = b.math("MAXIMUM", b.math("MAXIMUM", b.math("ABSOLUTE", x), b.math("ABSOLUTE", y)), b.math("ABSOLUTE", z))
    inside = b.math("SUBTRACT", 1.0, b.math("GREATER_THAN", reach, 1.0))
    # |2w - 1| = |z|; the power is saturated as in CalculateAngleAttenuation.
    depth = b.math("SUBTRACT", 1.0, b.math("POWER", b.math("ABSOLUTE", z), v["Alpha Falloff"], clamp=True))
    receiver_normal = b.vmath("NORMALIZE", v["Normal"])
    up = b.vmath("NORMALIZE", v["Projector Z"])
    fade = b.nodes.new("ShaderNodeMapRange")
    fade.data_type, fade.interpolation_type, fade.clamp = "FLOAT", "SMOOTHSTEP", True
    b.links.new(b.vmath("DOT_PRODUCT", receiver_normal, up), fade.inputs["Value"])
    b.links.new(v["Angle Fade Threshold"], fade.inputs["From Min"])
    fade.inputs["From Max"].default_value = 1.0
    attenuation = b.math("MULTIPLY", depth, fade.outputs["Result"])
    opacity = b.math("MULTIPLY", b.math("MULTIPLY", v["Material Opacity"], v["Instance Opacity"]), attenuation)
    opacity = b.math("MULTIPLY", b.math("MULTIPLY", opacity, v["Decal Alpha"]), inside)
    # Fixed-point G-buffer targets clamp each blend factor to [0, 1].
    weight_color = b.math("MULTIPLY", opacity, v["Color Blend Factor"], clamp=True)
    weight_normal = b.math("MULTIPLY", opacity, v["Normal Blend Factor"], clamp=True)
    weight_gloss = b.math("MULTIPLY", opacity, v["Glossy Specular Blend Factor"], clamp=True)

    receiver, decal, mode = v["Albedo"], v["Decal Albedo"], v["Albedo Blend Mode"]
    albedo = b.vmath("SCALE", decal, b.is_mode(mode, 0))
    for index, blended in ((1, b.overlay_approx_vector(receiver, decal)),
                           (2, b.vmath("MULTIPLY", receiver, decal)),
                           (3, b.overlay_approx_vector(decal, receiver))):
        albedo = b.vmath("ADD", albedo, b.vmath("SCALE", blended, b.is_mode(mode, index)))

    detail = v["Decal Normal"]
    base = b.vmath("ADD", receiver_normal, up)
    flipped = b.vmath("SUBTRACT", b.vmath("SCALE", up, b.math("MULTIPLY", b.vmath("DOT_PRODUCT", detail, up), 2.0)), detail)
    add_detail = b.vmath("NORMALIZE", b.vmath(
        "SUBTRACT", b.vmath("SCALE", base, b.vmath("DOT_PRODUCT", base, flipped)), b.vmath("SCALE", flipped, b.vmath("DOT_PRODUCT", base, up))))
    decal_normal = b.mix_vector(b.is_mode(v["Normal Blend Mode"], 1), detail, add_detail)
    normal = b.vmath("NORMALIZE", b.mix_vector(weight_normal, b.max_abs_encoded(receiver_normal), b.max_abs_encoded(decal_normal)))

    overlay_gloss = b.is_mode(v["Spec Gloss Blend Mode"], 1)
    receiver_y = b.vmath("DOT_PRODUCT", v["Reflectance"], LUMINANCE_WEIGHTS)
    grey = b.mix_float(overlay_gloss, v["Decal Reflectance"], b.overlay_approx(receiver_y, v["Decal Reflectance"]))
    smooth = b.mix_float(overlay_gloss, v["Decal Smoothness"], b.overlay(v["Smoothness"], v["Decal Smoothness"]))
    return {
        "Albedo": b.mix_vector(weight_color, receiver, albedo),
        "Normal": normal,
        "Smoothness": b.mix_float(weight_gloss, v["Smoothness"], smooth),
        "Reflectance": b.mix_vector(weight_gloss, v["Reflectance"], b.combine(grey, grey, grey)),
        "Opacity": opacity,
    }


def _layer(b: _Body, v: dict[str, Any]) -> dict[str, Any]:
    # Not Separate XYZ: its free Z would keep a stack place in each layer (``separate_axes.py``).
    red, green = (b.vmath("DOT_PRODUCT", v["Normal Texel"], axis) for axis in ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0)))
    # UnpackNormalMap: shader x from the texel's green, y from its red (``detail_utils``).
    nx = b.math("MULTIPLY_ADD", green, 2.0, -1.0)
    ny = b.math("MULTIPLY_ADD", red, 2.0, -1.0)
    nz = b.math("SQRT", b.math("MAXIMUM", b.math("SUBTRACT", 1.0, b.math("ADD", b.math("MULTIPLY", nx, nx), b.math("MULTIPLY", ny, ny))), RECONSTRUCT_EPSILON))
    world = b.vmath("ADD", b.vmath("ADD", b.vmath("SCALE", v["Projector X"], nx),
                                   b.vmath("SCALE", v["Projector Y"], b.math("MULTIPLY", ny, -1.0))),
                    b.vmath("SCALE", v["Projector Z"], nz))
    return {
        "Albedo": b.vmath("MULTIPLY", v["Base Color"], v["Diffuse"]),
        "Alpha": b.math("MULTIPLY", v["Base Alpha"], v["Opacity Texel"]),
        "Normal": b.vmath("NORMALIZE", world),
        "Smoothness": b.math("MULTIPLY", v["Smoothness Texel"], v["Gloss"]),
        "Reflectance": b.vmath("DOT_PRODUCT", b.vmath("MULTIPLY", v["Specular Texel"], v["Specular"]), LUMINANCE_WEIGHTS),
    }


def ensure_projected_decal_group() -> Any:
    return _group(PROJECTED_DECAL_GROUP, PROJECTED_DECAL_VERSION, _COMPOSE_INPUTS, _COMPOSE_OUTPUTS,
                  {"Instance Opacity": 1.0}, _compose)


def ensure_projected_decal_layer_group() -> Any:
    return _group(PROJECTED_DECAL_LAYER_GROUP, PROJECTED_DECAL_LAYER_VERSION, _LAYER_INPUTS, _LAYER_OUTPUTS,
                  _LAYER_DEFAULTS, _layer)


def ensure_projected_decal_chain_group() -> Any:
    return _group(PROJECTED_DECAL_CHAIN_GROUP, PROJECTED_DECAL_CHAIN_VERSION, RECEIVER_SOCKETS, RECEIVER_SOCKETS,
                  {}, lambda b, v: {name: v[name] for name, _ in RECEIVER_SOCKETS})
