"""The exporter makes the node groups of a shader graph as the add-on does (WOR-3709, WOR-3710).

``crates/starbreaker-nodes`` is the Rust port of ``shader_graph_plan.plan_graph``, of
``importer/graph_emit.py`` with ``graph_emit_pixel.py``, and of ``translated._is_print``. Both sides
read ``crates/starbreaker-nodes/tests/fixtures/``, and both must give what the files hold:

- ``two_stages.plan.json``: the plan of the hand-made graph ``two_stages.json``.
- ``emitted_groups.json``: for each graph of ``CASES``, every node of every group in the order in which
  it is made, with its label, settings, values, links and drivers. ``CASES`` has each operation, mesh
  attribute and view input of the contract.
- ``mips.json``: for some images, the PNG file of level 0 and of each mip level (``mip_chain.mip_pngs``), in hex.
- ``prints.json``: which materials are prints.
- ``face_controls.json``: the controls group of a character (``character/face_nodes.py``) and the controls of some materials.

After a change to one of these modules, write the files again with
``python3 tests/test_graph_plan_parity.py --write`` and port the change.
"""

from __future__ import annotations

import json
import struct
import sys
import types
import unittest
from pathlib import Path
from typing import Any
from unittest import mock

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))
sys.path.insert(0, str(ADDON_ROOT / "tests"))

import fake_nodes  # noqa: E402
import numpy as np  # noqa: E402
import shader_graph_samples as samples  # noqa: E402
import test_translated  # noqa: E402,F401  (makes the bpy stubs)
from test_graph_emit_mip import FakeImage, FakeImages  # noqa: E402

from starbreaker_addon.character import face_nodes  # noqa: E402
from starbreaker_addon.character.face_controls import controls_for, parse_controls  # noqa: E402
from starbreaker_addon.runtime.importer import graph_emit, translated  # noqa: E402
from starbreaker_addon.runtime.mip_chain import mip_pngs, stored_png  # noqa: E402
from starbreaker_addon.runtime.shader_graph import OPERATIONS, load_graph, parse_graph  # noqa: E402
from starbreaker_addon.runtime.shader_graph_plan import (  # noqa: E402
    MESH_ATTRIBUTE_SOURCES, VIEW_INPUTS, VIEW_TIME_BUFFER, MaterialBinding, plan_graph,
)

FIXTURES = ADDON_ROOT.parent / "crates" / "starbreaker-nodes" / "tests" / "fixtures"
GOLDEN = FIXTURES / "two_stages.plan.json"
EMITTED = FIXTURES / "emitted_groups.json"
PRINTS = FIXTURES / "prints.json"
MIPS = FIXTURES / "mips.json"
FACE = FIXTURES / "face_controls.json"


def summary() -> dict[str, Any]:
    graph = load_graph(FIXTURES / "two_stages.json")
    plan = plan_graph(graph)
    inputs = {item.name: item for item in graph.inputs}

    def source(value: Any) -> list[Any]:
        return [value.kind, value.value, value.index]

    return {
        "regions": {region.name: graph_emit.region_key(graph.family, region, inputs) for region in graph.regions},
        "region_names": [
            graph_emit.region_group_name(graph.family, graph_emit.region_key(graph.family, region, inputs), region.name)
            for region in graph.regions
        ],
        "stages": [
            {
                "ops": [op.id for op in stage.ops],
                "inputs": [[socket.name, socket.value_type, *source(socket.source)] for socket in stage.inputs],
                "outputs": [[socket.name, socket.value_type] for socket in stage.outputs],
            }
            for stage in plan.stages
        ],
        "samples": [[sample.op.id, *source(sample.uv)] for sample in plan.samples],
        "outputs": {name: source(value) for name, value in plan.outputs.items()},
    }


# -- the graphs --------------------------------------------------------------------


def _sum(values: list[tuple[str, Any]]) -> tuple[list[dict], dict]:
    """The operations that add up ``(type, reference)`` values, so that each one is live."""
    ops: list[dict] = []
    total: Any = [0.25, 0.5, 0.75]
    for index, (value_type, value) in enumerate(values):
        if value_type == "float":
            ops.append({"id": f"wide{index}", "op": "combine", "args": [value, 0.1, 0.2]})
            value = {"op": f"wide{index}"}
        ops.append({"id": f"sum{index}", "op": "vadd", "args": [total, value]})
        total = {"op": f"sum{index}"}
    return ops, total


def _operations() -> dict[str, Any]:
    """Each operation of the contract one time, on parameters and on constants."""
    inputs = [samples.parameter(name, "vector" if name.startswith("V") else "float") for name in samples.OP_VALUES]
    ops, values = [], []
    for op, kinds in samples.OPERANDS.items():
        args: list[Any] = [{"input": ("V" if kind == "v" else "") + "ABC"[index]} for index, kind in enumerate(kinds)]
        if len(kinds) > 1:
            args[-1] = [0.0, 0.5, 1.0] if kinds[-1] == "v" else 0.0
        ops.append({"id": op, "op": op, "args": args, "label": f"The {op}"})
        result = OPERATIONS[op][1]
        if isinstance(result, dict):
            values += [(value_type, {"op": op, "output": name}) for name, value_type in result.items()]
        else:
            values.append((result, {"op": op}))
    more, total = _sum(values)
    return samples.document("operations", inputs, ops + more, {"albedo": total})


def _mesh_input(name: str) -> dict[str, str]:
    value_type = "float" if name in ("color_alpha", "front_facing") else "vector"
    return {"name": name, "class": "mesh_attribute", "type": value_type, "attribute": name}


def _reads(key: str, inputs: list[dict]) -> dict[str, Any]:
    """A graph that reads each of ``inputs``, first in a region and then at the top level."""
    split = [{"id": "clock", "op": "separate", "args": [{"input": VIEW_TIME_BUFFER}]}]
    split = split if any(item["name"] == VIEW_TIME_BUFFER for item in inputs) else []
    values = [("float", {"op": "clock", "output": "x"}) if item["name"] == VIEW_TIME_BUFFER else (item["type"], {"input": item["name"]})
              for item in inputs]
    ops, total = _sum(values)
    region = {"name": "Reads", "inputs": [], "ops": split + ops, "outputs": [{"name": "Sum", "type": "vector", "value": total}]}
    call = {"id": "region", "op": "call", "args": [], "region": "Reads"}
    ops, total = _sum([*reversed(values), ("vector", {"op": "region", "output": "Sum"})])
    return samples.document(key, inputs, [call, *split, *ops], {"albedo": total}, [region])


def _levels() -> dict[str, Any]:
    """Reads at a level: of an engine texture in a region and at the top level, and of a material texture
    with a level from a stage and with a constant one."""
    def read(name: str, texture: str, level: Any) -> dict[str, Any]:
        return {"id": name, "op": "sample_level", "args": [{"input": "UV"}, level], "texture": texture, "label": f"The {name}"}

    inputs = [samples.UV, samples.parameter("Bias"), samples.texture("Table", "linear", "engine_texture"),
              samples.texture("Bumps", "signed", "engine_texture"), samples.texture("Map"), samples.texture("Other")]
    inner = [read("inner", "Table", {"socket": "Level"}), read("bumps", "Bumps", -2.0)]
    more, total = _sum([("vector", {"op": "inner", "output": "color"}), ("vector", {"op": "bumps", "output": "color"}),
                        ("float", {"op": "bumps", "output": "alpha"})])
    region = {"name": "Reads", "inputs": [{"name": "Level", "type": "float"}], "ops": inner + more,
              "outputs": [{"name": "Sum", "type": "vector", "value": total}]}
    ops = [{"id": "lod", "op": "mul", "args": [{"input": "Bias"}, 2.0]},
           {"id": "region", "op": "call", "args": [{"op": "lod"}], "region": "Reads"},
           read("outer", "Table", {"op": "lod"}), read("map", "Map", {"op": "lod"}), read("other", "Other", -3.5)]
    more, total = _sum([("vector", {"op": "region", "output": "Sum"}), ("vector", {"op": "outer", "output": "color"}),
                        ("vector", {"op": "map", "output": "color"}), ("float", {"op": "other", "output": "alpha"})])
    return samples.document("levels", inputs, ops + more, {"albedo": total}, [region])


def cases() -> list[dict[str, Any]]:
    views = [{"name": name, "class": "view", "type": value_type} for name, value_type in VIEW_INPUTS.items()]
    return [
        _operations(),
        _reads("mesh-attributes", [_mesh_input(name) for name in sorted(MESH_ATTRIBUTE_SOURCES)]),
        # Each alone, in the other order: a node that two inputs share is made by the first.
        *(_reads(f"mesh-{name}", [_mesh_input(name)]) for name in ("uv_pixel_y", "position_step_y", "uv2_step_y")),
        _reads("view-inputs", views),
        *(_reads(f"view-{item['name']}", [item]) for item in views if item["name"] in ("view_tangent", "camera_right", "view_dither")),
        samples.constants(),
        samples.parallax(2),
        _levels(),
        samples.some_axes(),
    ]


# -- what the add-on makes of them ---------------------------------------------------

#: The parts of a fake node that are no settings of it.
_NOT_SETTINGS = {"tree", "bl_idname", "name", "label", "location", "width", "image", "inputs", "outputs", "_node_tree"}


def _number(value: float) -> float:
    """``value`` as a socket stores it."""
    return struct.unpack("f", struct.pack("f", value))[0]


def _stored(value: Any) -> Any:
    return [_number(item) for item in value] if isinstance(value, (tuple, list)) else _number(value)


def _group(tree: fake_nodes.Tree, assigned: set[int]) -> dict[str, Any]:
    number = {id(node): index for index, node in enumerate(tree.nodes)}
    place = {id(socket): (number[id(node)], index)
             for node in tree.nodes for sockets in (node.inputs, node.outputs) for index, socket in enumerate(sockets)}
    nodes = []
    for node in tree.nodes:
        row: dict[str, Any] = {"type": node.bl_idname}
        if node.label:
            row["label"] = node.label
        settings = {key: value for key, value in vars(node).items() if key not in _NOT_SETTINGS}
        if settings:
            row["settings"] = settings
        if node.node_tree is not None:
            row["group"] = node.node_tree.name
        for side, sockets in (("inputs", node.inputs), ("outputs", node.outputs)):
            values = {str(index): _stored(socket.default_value) for index, socket in enumerate(sockets)
                      if id(socket) in assigned and not (side == "inputs" and socket.is_linked)}
            if values:
                row[side] = values
        nodes.append(row)
    result = {
        "name": tree.name,
        "interface": [[item.in_out, item.name, item.socket_type] for item in tree.interface.items_tree],
        "nodes": nodes,
        "links": sorted([*place[id(link.from_socket)], *place[id(link.to_socket)]] for link in tree.links),
        "hidden": [index for index, socket in enumerate(tree.nodes[0].outputs) if socket.hide],
    }
    if tree.animation_data is not None:
        result["drivers"] = [
            {"socket": place[id(curve.socket)], "expression": curve.driver.expression, "variables": [
                [variable.name, variable.targets[0].data_path,
                 variable.targets[0].fallback_value if getattr(variable.targets[0], "use_fallback_value", False) else None]
                for variable in curve.driver.variables
            ]}
            for curve in tree.animation_data.drivers
        ]
    return result


def _record_values(assigned: set[int], kept: list) -> Any:
    """While it is on, ``assigned`` gets the id of each socket whose value is set after its constructor."""
    def set_attribute(socket: Any, name: str, value: Any) -> None:
        object.__setattr__(socket, name, value)
        if name == "default_value" and hasattr(socket, "enabled"):
            assigned.add(id(socket))
            kept.append(socket)  # an id is unique only while the object lives

    return mock.patch.object(fake_nodes.Socket, "__setattr__", set_attribute, create=True)


def emitted(document: dict[str, Any], test: unittest.TestCase) -> list[dict[str, Any]]:
    """The groups that the add-on makes for the graph, by name."""
    bpy = fake_nodes.install(test)
    assigned: set[int] = set()
    kept: list = []
    images: dict[str, FakeImage] = {}

    def load_image(source: Any) -> FakeImage:
        # The name that the exporter gives the image of this file, and the size that its test uses.
        return images.setdefault(source.name, FakeImage(f"{source.name}.png (stored)", 4, 2))

    with (mock.patch.object(bpy.data, "images", FakeImages(), create=True),
          _record_values(assigned, kept)):
        graph_emit.ensure_graph_groups(plan_graph(parse_graph(document)), load_image)
        for name in (item["name"] for item in document["inputs"] if item["class"] == "texture"):
            if any(op["op"] == "sample_level" and op["texture"] == name for op in document["ops"]):
                graph_emit.ensure_mip_group(load_image(types.SimpleNamespace(name=name)))  # translated.py makes it
    return [_group(tree, assigned) for tree in sorted(bpy.data.node_groups, key=lambda tree: tree.name)]


def emitted_groups() -> list[dict[str, Any]]:
    test = unittest.TestCase()
    try:
        return [{"graph": document, "groups": emitted(document, test)} for document in cases()]
    finally:
        test.doCleanups()


def prints() -> list[dict[str, Any]]:
    """Materials with their verdict. ``Specular`` is the reflectance of the game's decals (WOR-3546)."""
    full, metal = [1.0, 1.0, 1.0], [1.0, 0.8, 0.3]
    colour, wear, mask = samples.parameter("Specular", "vector"), samples.parameter("Wear Specular", "vector"), samples.texture("Mask")
    amount = samples.parameter("Amount")
    blend = [{"id": "f0", "op": "vmix", "args": [{"input": "Specular"}, {"input": "Wear Specular"}, {"input": "Amount"}]}]
    textured = [
        {"id": "read", "op": "sample", "args": [[0.5, 0.5, 0.0]], "texture": "Mask"},
        {"id": "f0", "op": "vmul", "args": [{"input": "Specular"}, {"op": "read", "output": "color"}]},
    ]
    in_region = [{"id": "f0", "op": "combine", "args": [1.0, 1.0, 1.0]}]
    rows = []
    for name, lighting, inputs, ops, reflectance, values in (
        ("a full colour", "standard", [colour], [], {"input": "Specular"}, {"Specular": full}),
        ("a full colour of cloth", "cloth", [colour], [], {"input": "Specular"}, {"Specular": full}),
        ("a full colour with a coat", "clear_coat", [colour], [], {"input": "Specular"}, {"Specular": full}),
        ("a full colour of skin", "skin", [colour], [], {"input": "Specular"}, {"Specular": full}),
        ("a metal", "standard", [colour], [], {"input": "Specular"}, {"Specular": metal}),
        ("one full colour of two", "standard", [colour, wear, amount], blend, {"op": "f0"}, {"Specular": metal, "Wear Specular": full, "Amount": 1.0}),
        ("a full number is no colour", "standard", [colour, wear, amount], blend, {"op": "f0"}, {"Specular": metal, "Wear Specular": metal, "Amount": 1.0}),
        ("a texture on the way", "standard", [colour, mask], textured, {"op": "f0"}, {"Specular": full}),
        ("a full constant", "standard", [], [], full, {}),
        ("a constant of one number", "standard", [], [], 1.0, {}),
        ("numbers in an operation", "standard", [], in_region, {"op": "f0"}, {}),
        ("just below full", "standard", [], [], [0.99, 1.0, 1.0], {}),
    ):
        document = samples.document("print", inputs, ops, {"reflectance": reflectance})
        document["outputs"]["lighting_type"] = lighting
        verdict = translated._is_print(parse_graph(document), MaterialBinding("print", values, {}))
        rows.append({"name": name, "graph": document, "values": values, "print": verdict})
    return rows


def mips() -> list[list[str]]:
    """Sides that are odd, one texel and not a power of two, with means that end in a half."""
    rows = []
    for width, height in ((8, 8), (5, 3), (1, 6), (7, 1), (1, 1)):
        texels = ((np.arange(width * height * 4) ** 2 * 7 + 3) % 256).astype(np.uint8).reshape(height, width, 4)
        rows.append([png.hex() for png in (stored_png(texels), *mip_pngs(texels / 255.0))])
    return rows


def face() -> dict[str, Any]:
    """Each kind of control, numbers that Python prints with an exponent, a second control of one input
    (the first one counts), values of a wrong shape, and a target that is written in another way."""
    head, body = "Characters/me/head.mtl", "Characters/me/body.mtl"

    def control(name: str, kind: str, value: Any, *targets: tuple[str, list[int]], span: Any = None, **more: Any) -> dict[str, Any]:
        row = {"id": name, "input": name.rsplit("/")[-1], "type": kind, "value": value,
               "targets": [{"material": path, "submaterials": numbers} for path, numbers in targets], **more}
        return row if span is None else {**row, "range": span}

    character = {"controls": [
        control("Skin/Tone", "colour", [0.6172066330909729, 1e-05, 1], (head, [0]), (body, [0, 1])),
        control("Skin/Slot5", "pattern", True, (head, [0])),
        control("Skin/Freckles", "float", 0.5092329978942871, (head, [0]), span=[0.0, 1.0]),
        control("Skin/Slot9", "pattern", False, (head, [0])),
        control("Skin/Gloss", "float", 2, (head, [0]), span=[-1, 1e+16]),
        control("Other/Tone", "colour", [0.0, 0.0, 0.0], (head, [0])),
        control("Bad/Colour", "colour", [0.0, 0.0], (head, [0])),
        control("Bad/Kind", "switch", 1.0, (head, [0])),
    ]}
    test = unittest.TestCase()
    try:
        fake_nodes.install(test)
        assigned: set[int] = set()
        kept: list = []
        controls = parse_controls({"root_entity": {"character": character}})
        with _record_values(assigned, kept):
            tree = face_nodes.ensure_group("Me", controls)
        return {
            "character": character, "group": _group(tree, assigned), "node_names": [node.name for node in tree.nodes][1:],
            "texts": [tree[face_nodes.PROP_SIGNATURE], face_nodes.PROP_PATTERN + "Skin/Slot5"],
            "materials": [
                {"material": path, "index": index,
                 "controls": {name: item.id for name, item in controls_for(controls, path, index).items()}}
                for path, index in ((head, 0), ("Data\\characters\\Me\\Head.mtl", 0), (head, 1), (body, 1), ("Data/other.mtl", 0))
            ],
        }
    finally:
        test.doCleanups()


#: File -> what it must hold.
FILES = {GOLDEN: summary, EMITTED: emitted_groups, PRINTS: prints, MIPS: mips, FACE: face}


def _text(path: Path, value: Any) -> str:
    if path == EMITTED:  # one line for each node and each other part, so that a change is readable
        return json.dumps(value, ensure_ascii=False).replace('{"type"', '\n   {"type"').replace(', "links"', ',\n  "links"').replace(
            '{"name": "SB ', '\n  {"name": "SB ').replace('{"graph"', '\n{"graph"').replace(', "groups"', ',\n "groups"') + "\n"
    return json.dumps(value, indent=1, ensure_ascii=False) + "\n"


class GraphPlanParityTests(unittest.TestCase):
    maxDiff = 2000

    def test_the_files_that_the_exporter_tests_read_are_what_the_add_on_makes(self) -> None:
        for path, make in FILES.items():
            with self.subTest(path.name):
                self.assertEqual(json.loads(json.dumps(make())), json.loads(path.read_text(encoding="utf-8")))

    def test_the_cases_have_each_operation(self) -> None:
        used = {op["op"] for document in cases() for part in (document, *document["regions"]) for op in part["ops"]}
        self.assertEqual(set(OPERATIONS) - used, set())


if __name__ == "__main__":
    if "--write" in sys.argv:
        for path, make in FILES.items():
            path.write_text(_text(path, make()), encoding="utf-8", newline="\n")
    else:
        unittest.main()
