"""The group with the nodes that all projected decals of a material share (WOR-4025, WOR-4034).

A decal material is its receiver with the projector in front of the lighting. The nodes that only make the values
of the receiver are in one group, ``SB Receiver <material>``, which every decal on that material uses
(``importer/projected_decals.py``; the exporter: ``crates/starbreaker-nodes/src/shared_receiver.rs``).

- ``value_nodes(material)``: use it, and not ``material.node_tree.nodes``, to find the inputs, the palette or the
  stage groups of a material that can be a projected decal.
- ``ReceiverOwners``: a write to a node in the group reaches every material that uses it. Before a write that is
  only for some of them, those get a copy of the group.
"""

from __future__ import annotations

from typing import Any, Iterable, Iterator

import bpy

from .constants import PROP_DECAL_RECEIVER


def is_receiver_group(tree: Any) -> bool:
    get = getattr(tree, "get", None)
    return callable(get) and get(PROP_DECAL_RECEIVER) is not None


def _receiver_nodes(material: Any) -> list[Any]:
    nodes = getattr(getattr(material, "node_tree", None), "nodes", ())
    return [node for node in nodes if is_receiver_group(getattr(node, "node_tree", None))]


def value_nodes(material: Any) -> Iterator[Any]:
    """The nodes of the material, and those in its receiver group. Not those in other groups."""
    yield from getattr(getattr(material, "node_tree", None), "nodes", ())
    for node in _receiver_nodes(material):
        yield from node.node_tree.nodes


class ReceiverOwners:
    """Who writes each receiver group. ``keep``: materials whose values must not change."""

    def __init__(self, keep: Iterable[Any] = ()) -> None:
        self._writer: dict[Any, str | None] = {}
        self._copies: dict[tuple[Any, str], Any] = {}
        for material in keep:
            self.keep(material)

    def keep(self, material: Any) -> None:
        for node in _receiver_nodes(material):
            self._writer[node.node_tree] = None

    def own(self, material: Any, writer: str) -> None:
        """Before a write to ``material``: its groups become ones that only materials of ``writer`` use.
        Those that shared a group share the copy too."""
        for node in _receiver_nodes(material):
            tree = node.node_tree
            if self._writer.setdefault(tree, writer) == writer:
                continue
            if (tree, writer) not in self._copies:
                copy = self._copies[tree, writer] = tree.copy()
                self._writer[copy] = writer
            node.node_tree = self._copies[tree, writer]


def remove_unused_receiver_groups() -> None:
    for tree in [t for t in bpy.data.node_groups if t.users == 0 and is_receiver_group(t)]:
        bpy.data.node_groups.remove(tree)
