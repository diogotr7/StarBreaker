"""Write the add-on's fixed node groups, the node catalogue and its fixed meshes for the exporter (WOR-3335).

Usage, with Blender 5.1 (the file format that the exporter writes), from the repo root:

    <blender 5.1> -b --factory-startup --python-exit-code 1 \
        --python blender_addon/scripts/dump_node_data.py [-- <folder>]

It writes three files to ``crates/starbreaker-nodes/data/`` (or to ``<folder>``):

- ``fixed_groups.json``: each node group whose content does not depend on a material, as the
  add-on's own functions make it (``build_fixed_groups``). The version stamps are in ``properties``.
- ``node_catalogue.json``: a new node of each type that the add-on's code names (``used_node_types``),
  with the ``name`` that Blender gives it. ``emitter_version`` is the version of the graph groups.
- ``mesh_objects.json``: the meshes of the fog volumes and radar holograms (``mesh_object_data.py``).

The data comes from an uncompressed ``.blend`` that Blender saves (``blend_dna.py``), so the numbers
are those a written file needs. In the first two files a node has:

- ``type``: its legacy number; ``custom``: ``custom1`` to ``custom4``; ``storage``: the struct and its fields, or null;
- ``inputs`` and ``outputs``: every socket in order, also hidden and unavailable ones, with
  the raw ``flag`` bits (2 hidden, 4 linked, 8 unavailable), and ``default`` as the struct of
  its default value, or null;
- ``settings``: the same settings by their Python names, to read and compare. In the catalogue each
  has its type, default, and the number of each enum value.

A link is ``[from node, socket identifier, to node, socket identifier]``. Not here: the lamp gobo group
(the exporter writes lamps itself), ``StarBreaker Runtime DDNA Roughness`` (only the last hand-made
builder uses it, and the exporter does not take over that builder), and groups made per image,
palette, character or graph. ``tests/test_node_data_blender.py`` finds old files.
"""

from __future__ import annotations

import ast
import json
import re
import sys
import tempfile
from pathlib import Path
from typing import Any

import bpy

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path[:0] = [str(ADDON_ROOT), str(Path(__file__).resolve().parent)]
from blend_dna import BlendFile, Struct, short_float  # noqa: E402
from mesh_object_data import mesh_objects  # noqa: E402
from starbreaker_addon.runtime.importer import PackageImporter  # noqa: E402
from starbreaker_addon.runtime.importer import (  # noqa: E402
    graph_emit, missing_data, projected_decal_nodes, relief_pom_game_tangent, to_principled,
)

FORMAT = (5, 1)
DATA = ADDON_ROOT.parent / "crates" / "starbreaker-nodes" / "data"
LINE_WIDTH = 240  # one socket is one line
_NODE_TYPE = re.compile(r"(Shader|Geometry|Function)Node(?!Tree$)\w+|NodeGroupInput|NodeGroupOutput|NodeFrame|NodeReroute")
_CATALOGUE_TREES = {"ShaderNodeTree": "shader", "GeometryNodeTree": "geometry"}


def build_fixed_groups() -> None:
    """Make each fixed group with the add-on's own function."""
    for lighting_type in to_principled._BUILDERS:
        to_principled.ensure_to_principled_group(lighting_type)
        if lighting_type in to_principled.PRINT_LIGHTING_TYPES:
            to_principled.ensure_to_principled_group(lighting_type, is_print=True)
    importer = object.__new__(PackageImporter)  # these methods read nothing from the package
    importer._ensure_runtime_nodraw_group()
    importer._ensure_runtime_shadowless_wrapper_group()
    importer._ensure_runtime_backface_cull_group()
    importer._ensure_runtime_decal_card_edge_group()
    importer._ensure_tint_decal_adaptor_group()
    missing_data._ensure_missing_data_group()
    relief_pom_game_tangent.frame_group()
    projected_decal_nodes.ensure_projected_decal_group()
    projected_decal_nodes.ensure_projected_decal_layer_group()
    projected_decal_nodes.ensure_projected_decal_chain_group()


def used_node_types() -> list[str]:
    """Each node type that the add-on's code names in a string."""
    found = set()
    for path in sorted((ADDON_ROOT / "starbreaker_addon").rglob("*.py")):
        for item in ast.walk(ast.parse(path.read_text(encoding="utf-8"))):
            if isinstance(item, ast.Constant) and isinstance(item.value, str) and _NODE_TYPE.fullmatch(item.value):
                found.add(item.value)
    return sorted(found)


def build_catalogue_trees(types: list[str]) -> dict[str, str]:
    """One node of each type, named after its type. Gives the names that Blender gave them."""
    trees = {kind: bpy.data.node_groups.new(name, kind) for kind, name in _CATALOGUE_TREES.items()}
    names = {}
    for idname in types:
        geometry = idname.startswith(("GeometryNode", "FunctionNode"))
        node = trees["GeometryNodeTree" if geometry else "ShaderNodeTree"].nodes.new(idname)
        names[idname], node.name = node.name, idname
    return names


def saved(trees: set[Any]) -> dict[str, Struct]:
    """The node trees as Blender saves them, by name."""
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "trees.blend"
        bpy.data.libraries.write(str(path), trees, compress=False)
        file = BlendFile(path)
    return {tree["id"]["name"][2:]: tree for tree in file.blocks("NT")}


def _value(value: Any) -> Any:
    if isinstance(value, float):
        return short_float(value)
    return [_value(item) for item in value] if hasattr(value, "__len__") and not isinstance(value, str) else value


def _setting_properties(node: Any) -> list[Any]:
    base = bpy.types.Node.bl_rna.properties
    return [prop for prop in node.bl_rna.properties
            if prop.identifier not in base and prop.type not in ("POINTER", "COLLECTION") and not prop.is_readonly]


def _pointed(file: BlendFile, address: int) -> dict[str, Any] | None:
    if not address:
        return None
    data = file.follow(address)
    return {"struct": data.name, **data.plain()}


def _sockets(node: Struct, side: str) -> list[dict[str, Any]]:
    return [
        {**{key: socket[key] for key in ("identifier", "name", "idname", "type", "flag", "limit")},
         "default": _pointed(node.file, socket["default_value"])}
        for socket in node.file.items(node[side])
    ]


def _node(node: Struct, settings: dict[str, Any]) -> dict[str, Any]:
    return {
        "type": node["type"],
        "custom": [node[f"custom{index}"] for index in range(1, 5)],
        "storage": _pointed(node.file, node["storage"]),
        "settings": settings,
        "inputs": _sockets(node, "inputs"),
        "outputs": _sockets(node, "outputs"),
    }


def _refuse_pointers(where: str, value: Any) -> None:
    """The dump has no place for data behind another pointer: stop, do not lose it."""
    if isinstance(value, dict):
        if "pointer_to" in value:
            raise ValueError(f"{where} points to a {value['pointer_to']}, which the dump does not write")
        for item in value.values():
            _refuse_pointers(where, item)
    elif isinstance(value, list):
        for item in value:
            _refuse_pointers(where, item)


def _interface(tree: Struct) -> list[dict[str, Any]]:
    panel = tree["tree_interface"]["root_panel"]
    rows = []
    for item in tree.file.pointers(panel["items_array"], panel["items_num"]):
        if item.name != "bNodeTreeInterfaceSocket":
            raise ValueError(f"{tree['id']['name'][2:]}: the dump does not write a {item.name}")
        if _text(item, "default_attribute_name"):
            raise ValueError(f"{tree['id']['name'][2:]}: socket {_text(item, 'name')} has a default attribute name, which the dump does not write")
        texts = {key: _text(item, key) for key in ("identifier", "name", "socket_type", "description")}
        numbers = {key: value for key, value in item.plain().items() if isinstance(value, (int, float))}
        rows.append({**texts, **numbers, "data": _pointed(tree.file, item["socket_data"])})
    return rows


def _text(item: Struct, field: str) -> str:
    """A string that the struct points to."""
    address = item[field]
    if not address:
        return ""
    start = item.file.follow(address).offset
    return item.file.data[start:item.file.data.index(b"\0", start)].decode()


def fixed_group(tree: Any, stored: Struct, names: set[str]) -> dict[str, Any]:
    file = stored.file
    if tree.animation_data is not None:
        raise ValueError(f"{tree.name} has animation data, which the dump does not write")
    nodes = {}
    for node in file.items(stored["nodes"]):
        live = tree.nodes[node["name"]]
        if live.mute or live.parent is not None:
            raise ValueError(f"{tree.name}: node {live.name} is muted or in a frame, which the dump does not write")
        group = file.follow(node["id"])["id"]["name"][2:] if node["id"] else None
        if group is not None and (live.bl_idname != "ShaderNodeGroup" or group not in names):
            raise ValueError(f"{tree.name}: node {live.name} uses {group}, which is not in the dump")
        nodes[live.name] = {
            "idname": live.bl_idname, "label": live.label, "group": group,
            "location": _value(live.location), "width": _value(live.width), "hide": live.hide,
            **_node(node, {prop.identifier: _value(getattr(live, prop.identifier)) for prop in _setting_properties(live)}),
        }
    result = {
        "properties": {key: tree[key] for key in tree.keys()},
        "interface": _interface(stored),
        "nodes": nodes,
        "links": [
            [file.follow(link["fromnode"])["name"], file.follow(link["fromsock"])["identifier"],
             file.follow(link["tonode"])["name"], file.follow(link["tosock"])["identifier"]]
            for link in file.items(stored["links"])
        ],
    }
    _refuse_pointers(tree.name, result)
    return result


def catalogue_node(name: str, live: Any, stored: Struct) -> dict[str, Any]:
    settings = {}
    for prop in _setting_properties(live):
        row = {"type": prop.type, "default": _value(getattr(live, prop.identifier))}
        if prop.type == "ENUM":
            row["values"] = {item.identifier: item.value for item in prop.enum_items}
        settings[prop.identifier] = row
    return {"name": name, "width": _value(live.width), **_node(stored, settings)}


def to_json(value: Any, indent: str = "") -> str:
    """JSON with each object or list on one line if it fits, so a changed value is a short diff."""
    line = json.dumps(value, ensure_ascii=False, allow_nan=False)
    if len(indent) + len(line) <= LINE_WIDTH or not isinstance(value, (dict, list)) or not value:
        return line
    inner = indent + " "
    if isinstance(value, dict):
        rows = [f"{json.dumps(key, ensure_ascii=False)}: {to_json(item, inner)}" for key, item in value.items()]
        opening, closing = "{", "}"
    else:
        rows, opening, closing = [to_json(item, inner) for item in value], "[", "]"
    return f"{opening}\n{inner}" + f",\n{inner}".join(rows) + f"\n{indent}{closing}"


def main() -> None:
    if bpy.app.version[:2] != FORMAT:
        raise SystemExit(f"This needs Blender {FORMAT[0]}.{FORMAT[1]}, the format that the exporter writes, not {bpy.app.version_string}")
    folder = Path(sys.argv[sys.argv.index("--") + 1]) if "--" in sys.argv else DATA
    bpy.ops.wm.read_factory_settings(use_empty=True)

    build_fixed_groups()
    live = {tree.name: tree for tree in bpy.data.node_groups}
    stored = saved(set(live.values()))
    groups = {name: fixed_group(live[name], stored[name], set(live)) for name in sorted(live)}

    names = build_catalogue_trees(used_node_types())
    trees = [bpy.data.node_groups[name] for name in _CATALOGUE_TREES.values()]
    stored = saved(set(trees))
    catalogue = {
        node["name"]: catalogue_node(names[node["name"]], tree.nodes[node["name"]], node)
        for tree in trees for node in stored[tree.name].file.items(stored[tree.name]["nodes"])
    }

    folder.mkdir(parents=True, exist_ok=True)
    versions = {"emitter_version": graph_emit.EMITTER_VERSION}
    for name, key, content in (
        ("fixed_groups", "groups", {"groups": groups}),
        ("node_catalogue", "nodes", {**versions, "nodes": dict(sorted(catalogue.items()))}),
        ("mesh_objects", "shapes", mesh_objects()),
    ):
        path = folder / f"{name}.json"
        path.write_text(to_json({"blender": list(FORMAT), **content}) + "\n", encoding="utf-8", newline="\n")
        print(f"{path}: {len(content[key])} {key}")


if __name__ == "__main__":
    main()
