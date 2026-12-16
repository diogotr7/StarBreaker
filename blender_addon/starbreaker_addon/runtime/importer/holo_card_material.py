"""The canvas of a Sphere3D radar card read as the vertex colour of its translated material (WOR-2223).

The card material (``holo_volume.card_material_sidecar``, shader ``UIPlane``, tokens
``VERTCOLORS`` / ``MONITOREFFECTS_VIDEO``) samples no texture: the engine draws each UI
primitive of the radar canvas as geometry, and the primitive's colour and alpha come in as the
vertex colour. The export has the canvas as one image, so here each canvas texel stands in for
the vertex colour of the primitive that covers it.

``canvas_as_vertex_colour`` rewires one material: every read of the mesh colour attribute
(``graph_emit.COLOR_ATTRIBUTE``) becomes a sample of the canvas at the card's UV, with the same
meaning (colour decoded from sRGB as Blender decodes a byte colour attribute; alpha as stored).
A shared graph group that reads the colour is copied for the card, never edited, so the other
materials of the variant keep the vertex colour. ``remove_unused_card_groups`` drops the copies
of removed cards.
"""

from __future__ import annotations

from typing import Any

import bpy

from ..constants import PROP_HOLO_VOLUME_ID
from .graph_emit import COLOR_ATTRIBUTE, UV_LAYERS


def _reads_colour(tree: Any, seen: dict[Any, bool]) -> bool:
    if tree in seen:
        return seen[tree]
    seen[tree] = False
    found = False
    for node in tree.nodes:
        if node.bl_idname == "ShaderNodeVertexColor" and node.layer_name == COLOR_ATTRIBUTE:
            found = True
        elif node.bl_idname == "ShaderNodeGroup" and node.node_tree is not None:
            found = _reads_colour(node.node_tree, seen) or found
    seen[tree] = found
    return found


def _rewire(tree: Any, image: Any, card_id: str, copies: dict[Any, Any], seen: dict[Any, bool]) -> int:
    """Replace the colour reads of ``tree`` (edited in place) and of the groups it uses. Returns the count."""
    replaced = 0
    for node in list(tree.nodes):
        if node.bl_idname == "ShaderNodeGroup" and node.node_tree is not None and _reads_colour(node.node_tree, seen):
            source = node.node_tree
            if source not in copies:
                copy = source.copy()
                copy.name = f"{source.name} {card_id}"
                copy[PROP_HOLO_VOLUME_ID] = card_id
                copies[source] = copy
                replaced += _rewire(copy, image, card_id, copies, seen)
            node.node_tree = copies[source]
        elif node.bl_idname == "ShaderNodeVertexColor" and node.layer_name == COLOR_ATTRIBUTE:
            texture = tree.nodes.new("ShaderNodeTexImage")
            texture.image = image
            texture.extension = "CLIP"
            texture.label = "Canvas (vertex colour)"
            texture.location = node.location
            uv = tree.nodes.new("ShaderNodeUVMap")
            uv.uv_map = UV_LAYERS["uv"]
            uv.location = (node.location[0] - 200.0, node.location[1])
            tree.links.new(uv.outputs[0], texture.inputs["Vector"])
            for output in ("Color", "Alpha"):
                for link in list(node.outputs[output].links):
                    tree.links.new(texture.outputs[output], link.to_socket)
            tree.nodes.remove(node)
            replaced += 1
    return replaced


def canvas_as_vertex_colour(material: Any, image: Any, card_id: str) -> int:
    """Read ``image`` where ``material`` reads the mesh colour. Returns the number of reads replaced."""
    return _rewire(material.node_tree, image, card_id, {}, {})


def remove_unused_card_groups() -> None:
    """Remove the unused group copies; a nested copy is unused once its outer copy is gone."""
    while unused := [t for t in bpy.data.node_groups if t.get(PROP_HOLO_VOLUME_ID) and t.users == 0]:
        for tree in unused:
            bpy.data.node_groups.remove(tree)
