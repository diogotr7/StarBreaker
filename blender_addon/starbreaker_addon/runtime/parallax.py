"""The Parallax control (WOR-3918): it works at once, in the finished materials, and builds nothing.

A material with parallax has the depth of the search as an input of its graph. Off sets that input to 0 and keeps
the depth on the node (``PROP_PARALLAX_DEPTH``); on puts it back. With a depth of 0 the graph gives the same picture
as the ``without_parallax`` graph of the exporter, and Cycles drops the search from the shader. The control is of
the scene, so it goes over every material of the file: also the paints that no slot shows, the decals that are a
copy of their host, and the clothes and gear of a character. ``package_passes`` calls it again after an append and after a pass.
"""

from __future__ import annotations

from typing import Any

from .constants import (
    PARALLAX_DEPTH_INPUTS,
    PROP_PARALLAX_DEPTH,
    SCENE_TRANSLATED_PARALLAX_DEFAULT,
    SCENE_TRANSLATED_PARALLAX_PROP,
)
from .receiver_groups import value_nodes


def sync_parallax(scene: Any) -> int:
    """Set the depth of each material to the control of ``scene`` (no scene: nothing renders); the number of
    nodes that changed."""
    if scene is None:
        return 0
    import bpy

    is_on = bool(getattr(scene, SCENE_TRANSLATED_PARALLAX_PROP, SCENE_TRANSLATED_PARALLAX_DEFAULT))
    changed = 0
    for material in bpy.data.materials:
        if material.library is not None or material.node_tree is None:
            continue
        for node in value_nodes(material):  # a group that decals share changes at the first of them
            if node.bl_idname == "ShaderNodeGroup":
                changed += _set_depth(node, is_on)
    return changed


def _set_depth(node: Any, is_on: bool) -> bool:
    socket = next((found for name in PARALLAX_DEPTH_INPUTS if (found := node.inputs.get(name)) is not None), None)
    if socket is None:
        return False
    if is_on:
        depth = node.get(PROP_PARALLAX_DEPTH)
        if depth is None:
            return False
        socket.default_value = depth
        del node[PROP_PARALLAX_DEPTH]
        return True
    if socket.default_value == 0.0:
        return False
    node[PROP_PARALLAX_DEPTH] = socket.default_value
    socket.default_value = 0.0
    return True
