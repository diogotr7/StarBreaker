"""Game normal colour -> Blender Normal Map colour.

An exported normal map image (``*_ddna_*``, role ``normal_gloss`` etc.) keeps
the game texture's channels in file order: red is the first channel, green the
second. The engine reads it with ``UnpackNormalMap(c) = ReconstructNormalZ(c.yx)``
(``NormalsCommon.cfib``): the shader normal's x is the image GREEN and y the
image RED. The shader's tangent frame is (tangent, bitangent, normal), and the
game's bitangent is minus Blender's (V runs down in the game, up in Blender).
So for Blender's tangent-space ``ShaderNodeNormalMap``:

    blender_red   = image_green
    blender_green = 1 - image_red
    blender_blue  = image_blue

``runtime.detail_utils.unpack_normal_map`` / ``shader_normal_to_blender`` are the
bpy-free reference. The conversion is affine, so it is also valid on a sum of
normal colours (the skin wrinkle deltas).

:func:`game_normal_color` inserts the conversion as plain nodes where a builder
or group takes a base normal colour for a Normal Map node. It goes inside the
consumer, not at the image node: image nodes are shared, and the POM code walks
from a group's normal colour input straight back to the image node.
"""

from __future__ import annotations

from typing import Any

#: Label of the Combine Color node that ends a conversion.
GAME_NORMAL_LABEL = "Game normal -> Blender"


def game_normal_color(nodes: Any, links: Any, color_socket: Any, *, location: tuple[float, float] = (0.0, 0.0)) -> Any:
    """Colour socket of ``color_socket`` (a game normal colour) for a Blender Normal Map."""
    x, y = location
    split = nodes.new("ShaderNodeSeparateColor")
    split.label = "Game normal colour"
    split.location = (x - 340, y)
    links.new(color_socket, split.inputs[0])
    flip = nodes.new("ShaderNodeMath")
    flip.operation = "SUBTRACT"
    flip.label = "1 - red"
    flip.location = (x - 170, y - 60)
    flip.inputs[0].default_value = 1.0
    links.new(split.outputs[0], flip.inputs[1])
    combine = nodes.new("ShaderNodeCombineColor")
    combine.label = GAME_NORMAL_LABEL
    combine.location = (x, y)
    links.new(split.outputs[1], combine.inputs[0])
    links.new(flip.outputs[0], combine.inputs[1])
    links.new(split.outputs[2], combine.inputs[2])
    return combine.outputs[0]


