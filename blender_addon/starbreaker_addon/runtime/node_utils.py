"""Low-level Blender node helpers used throughout the runtime.

Extracted from ``runtime.py`` in Phase 7. Pure helpers that do not depend
on ``PackageImporter`` state.
"""

from __future__ import annotations

from typing import Any

#: Blender 5.1's defaults, which the exporter writes (its format). A new node of 5.3 has others.
#: ``tests/test_new_node_defaults.py`` compares them with ``crates/starbreaker-nodes/data/node_catalogue.json``.
MIX_FACTOR_DEFAULT = 0.5
SUBSURFACE_SCALE_DEFAULT = 0.05


def new_node(nodes: Any, node_type: str) -> Any:
    """``nodes.new``, with the defaults of Blender 5.1 in each Blender version.

    For the node groups that the exporter also writes: a file of the exporter and one of the add-on
    then have the same values, also those that nothing reads (a linked factor, a subsurface of
    weight 0). Blender 5.3 reads ``RANDOM_WALK`` in a 5.1 file as ``RANDOM_WALK_LEGACY``."""
    node = nodes.new(node_type)
    if node_type == "ShaderNodeMix":
        node.inputs[0].default_value = MIX_FACTOR_DEFAULT
    elif node_type == "ShaderNodeBsdfPrincipled":
        node.inputs["Subsurface Scale"].default_value = SUBSURFACE_SCALE_DEFAULT
        if "RANDOM_WALK_LEGACY" in node.bl_rna.properties["subsurface_method"].enum_items:
            node.subsurface_method = "RANDOM_WALK_LEGACY"
    return node


def _input_socket(node: Any, *names: str) -> Any:
    for name in names:
        socket = node.inputs.get(name)
        if socket is not None:
            return socket
    if getattr(node, "bl_idname", "") == "ShaderNodeGroup":
        node_tree = getattr(node, "node_tree", None)
        if node_tree is not None:
            try:
                node.node_tree = node_tree
            except Exception:
                return None
            for name in names:
                socket = node.inputs.get(name)
                if socket is not None:
                    return socket
    return None


def _output_socket(node: Any, *names: str) -> Any:
    for name in names:
        socket = node.outputs.get(name)
        if socket is not None:
            return socket
    if getattr(node, "bl_idname", "") == "ShaderNodeGroup":
        node_tree = getattr(node, "node_tree", None)
        if node_tree is not None:
            try:
                node.node_tree = node_tree
            except Exception:
                return None
            for name in names:
                socket = node.outputs.get(name)
                if socket is not None:
                    return socket
    return None


def _set_group_input_default(group_input_node: Any, socket_name: str, value: Any) -> None:
    """Set the default value for a named output socket on a NodeGroupInput node.

    Used inside ``_ensure_runtime_*_group`` builders to seed identity defaults
    so callers may leave sockets unlinked without changing the composed
    behaviour.

    Also propagates the default to the group tree's interface socket so that
    newly created instances of the group pick up the same default on their
    unlinked input sockets. Without this, interface sockets start at their
    socket-type zero (e.g. Alpha=0.0) even when the internal Group Input
    node outputs default to the intended identity value (e.g. Alpha=1.0),
    causing fully-transparent materials whenever the caller does not wire
    the socket.
    """
    if group_input_node is None:
        return
    socket = group_input_node.outputs.get(socket_name)
    if socket is None:
        return
    try:
        socket.default_value = value
    except Exception:
        pass
    tree = getattr(group_input_node, "id_data", None)
    if tree is not None and hasattr(tree, "interface"):
        try:
            items = tree.interface.items_tree
        except Exception:
            items = ()
        for item in items:
            if (
                getattr(item, "in_out", None) == "INPUT"
                and getattr(item, "name", None) == socket_name
                and hasattr(item, "default_value")
            ):
                try:
                    item.default_value = value
                except Exception:
                    pass
                break


def _refresh_group_node_sockets(node: Any) -> None:
    if getattr(node, "bl_idname", "") != "ShaderNodeGroup":
        return
    node_tree = getattr(node, "node_tree", None)
    if node_tree is None:
        return
    try:
        node.node_tree = node_tree
    except Exception:
        return
