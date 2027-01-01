"""Record the nodes of the compositor that the display of a planet scene uses, for ``starbreaker-nodes``.

It writes ``crates/starbreaker-nodes/data/compositor_nodes.json``, in the form of ``node_catalogue.json``:

    blender -b --factory-startup --python-exit-code 1 --python blender_addon/scripts/compositor_node_data.py

The numbers come from a file that Blender saves (``blend_dna.py``). ``blender`` in the file is the version that made it.
"""

from __future__ import annotations

import json
import sys
import tempfile
from pathlib import Path
from typing import Any

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parent))
from blend_dna import BlendFile, Struct, short_float  # noqa: E402

TARGET = Path(__file__).resolve().parents[2] / "crates/starbreaker-nodes/data/compositor_nodes.json"
TYPES = (
    "CompositorNodeBlur", "CompositorNodeConvertToDisplay", "CompositorNodeGroup", "CompositorNodeImage", "CompositorNodeImageInfo",
    "CompositorNodeLevels", "CompositorNodeMapUV", "CompositorNodeNormalize", "CompositorNodeRLayers", "CompositorNodeSwitch",
)
#: The fields of a socket that the exporter reads.
SOCKET = ("identifier", "name", "idname", "flag")


def _plain(block: Struct) -> dict[str, Any]:
    """The fields of ``block`` without its pointers: a new node points at no data that it needs."""
    def without(value: Any) -> Any:
        if isinstance(value, dict):
            return None if "pointer_to" in value else {key: without(item) for key, item in value.items()}
        return [without(item) for item in value] if isinstance(value, list) else value
    return {"struct": block.name, **without(block.plain())}


def _pointed(node: Struct, address: int) -> dict[str, Any] | None:
    return _plain(node.file.follow(address)) if address else None


def _sockets(node: Struct, side: str) -> list[dict[str, Any]]:
    return [{**{key: socket[key] for key in SOCKET}, "default": _pointed(node, socket["default_value"])} for socket in node.file.items(node[side])]


def _settings(live: Any) -> dict[str, Any]:
    base = bpy.types.Node.bl_rna.properties
    rows = {}
    for prop in live.bl_rna.properties:
        if prop.identifier in base or prop.type in ("POINTER", "COLLECTION") or prop.is_readonly:
            continue
        rows[prop.identifier] = {"type": prop.type}
        if prop.type == "ENUM":
            rows[prop.identifier]["values"] = {item.identifier: item.value for item in prop.enum_items}
    return rows


tree = bpy.data.node_groups.new("compositor", "CompositorNodeTree")
names = {}
for idname in TYPES:
    node = tree.nodes.new(idname)
    names[idname], node.name = node.name, idname
with tempfile.TemporaryDirectory() as folder:
    path = Path(folder) / "new.blend"
    bpy.data.libraries.write(str(path), {tree}, compress=False)
    file = BlendFile(path)
    stored = {node["name"]: node for node in file.items(file.blocks("NT")[0]["nodes"])}
    nodes = {
        idname: {
            "name": names[idname],
            "width": short_float(tree.nodes[idname].width),
            "type": node["type"],
            "custom": [node[f"custom{index}"] for index in range(1, 5)],
            "storage": _pointed(node, node["storage"]),
            "settings": _settings(tree.nodes[idname]),
            "inputs": _sockets(node, "inputs"),
            "outputs": _sockets(node, "outputs"),
        }
        for idname, node in sorted(stored.items())
    }
lines = ",\n".join(f"  {json.dumps(idname)}: {json.dumps(node)}" for idname, node in nodes.items())
TARGET.write_text(f'{{\n "blender": {json.dumps(list(bpy.app.version[:2]))},\n "nodes": {{\n{lines}\n }}\n}}\n')
