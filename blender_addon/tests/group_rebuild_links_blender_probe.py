"""Headless Blender probe: a stale shared group keeps its users' links (WOR-2168).

Usage: ``blender -b --factory-startup --python group_rebuild_links_blender_probe.py -- <result.json>``.

A material uses ``SB To Principled Standard`` with a Value node linked into its first
input and its output linked to the Material Output. The group's stored version is then
made stale and the group is ensured again (what a ``TO_PRINCIPLED_*_VERSION`` bump does
to a saved scene). The same is done for the projected decal group. Writes the links of
each group node before and after, keyed by case.
"""

from __future__ import annotations

import json
import sys
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS.parent)]
from starbreaker_addon.runtime.importer.graph_emit import PROP_EMITTER_VERSION  # noqa: E402
from starbreaker_addon.runtime.importer.projected_decal_nodes import ensure_projected_decal_group  # noqa: E402
from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group  # noqa: E402


def links_of(node) -> dict:
    return {
        "inputs": len(node.inputs),
        "linked_inputs": [socket.name for socket in node.inputs if socket.is_linked],
        "output_linked": bool(node.outputs) and node.outputs[0].is_linked,
    }


def case(name: str, ensure) -> dict:
    material = bpy.data.materials.new(name)
    if material.node_tree is None:  # before Blender 5 a new material has no tree
        material.use_nodes = True
    tree = material.node_tree
    tree.nodes.clear()
    group = tree.nodes.new("ShaderNodeGroup")
    group.node_tree = ensure()
    value = tree.nodes.new("ShaderNodeValue")
    tree.links.new(value.outputs[0], group.inputs[0])
    tree.links.new(group.outputs[0], tree.nodes.new("ShaderNodeOutputMaterial").inputs[0])
    before = links_of(group)
    group.node_tree[PROP_EMITTER_VERSION] = -1  # stale: the next ensure rebuilds it
    rebuilt = ensure()
    return {
        "same_tree": rebuilt == group.node_tree,
        "rebuilt": rebuilt.get(PROP_EMITTER_VERSION) != -1,
        "before": before,
        "after": links_of(group),
    }


def main() -> None:
    result = Path(sys.argv[sys.argv.index("--") + 1])
    result.write_text(json.dumps({
        "blender": bpy.app.version_string,
        "cases": {
            "to_principled": case("to_principled", lambda: ensure_to_principled_group("standard")),
            "projected_decal": case("projected_decal", ensure_projected_decal_group),
        },
    }), encoding="utf-8")


main()
