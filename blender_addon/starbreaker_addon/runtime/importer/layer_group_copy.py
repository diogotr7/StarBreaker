"""A shared copy of a graph node group with some of its reads changed (WOR-1388, WOR-2618).

The relief POM host clone (``relief_pom_host_material.py``) needs graph groups that read other
mesh layers than the graph layers: the host's copy reads the ``starbreaker_decal_host_*``
layers, the decal's copy the game tangent (``relief_pom_game_tangent.py``). Each kind is one
shared copy per source group, named ``<source name><suffix>``.

``layer_group_copy(tree, suffix, reads, rewrite)`` returns ``tree`` when ``reads(tree)`` is
False (or ``tree`` is a copy), else the copy, where ``rewrite(copy, node)`` was called on each
node. ``rewrite`` calls ``layer_group_copy`` again for a nested group.

``graph_emit`` rebuilds a source group in place (same name) when its variant key or emitter
version changes; ``tree.copy()`` keeps that stamp, so a copy whose stamp differs from its
source's (or a source with no stamp) is built again and its users moved to the new copy. A copy that a paint
table uses keeps its users and gets another name (``shared_groups.py``).
"""

from __future__ import annotations

from typing import Any, Callable

import bpy

from .graph_emit import PROP_EMITTER_VERSION, PROP_VARIANT_KEY
from .shared_groups import tree_to_rebuild


def _stamp(tree: Any) -> tuple[Any, Any]:
    return tree.get(PROP_VARIANT_KEY), tree.get(PROP_EMITTER_VERSION)


def layer_group_copy(
    tree: Any, suffix: str, reads: Callable[[Any], bool], rewrite: Callable[[Any, Any], None]
) -> Any:
    """``tree``, or its shared copy (``suffix``) with ``rewrite`` applied, when ``reads(tree)``."""
    if tree.name.endswith(suffix) or not reads(tree):
        return tree
    name = tree.name + suffix
    old = bpy.data.node_groups.get(name)
    if old is not None and None not in _stamp(tree) and _stamp(old) == _stamp(tree):
        for node in tree.nodes:  # a nested source can be rebuilt on its own
            if node.bl_idname == "ShaderNodeGroup" and getattr(node, "node_tree", None) is not None:
                layer_group_copy(node.node_tree, suffix, reads, rewrite)
        return old
    copy = tree.copy()
    for node in list(copy.nodes):
        rewrite(copy, node)
    old = tree_to_rebuild(old)
    if old is not None:
        old.user_remap(copy)
        bpy.data.node_groups.remove(old)
    copy.name = name
    return copy
