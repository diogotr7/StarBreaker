"""The exporter makes the group of a palette as the add-on does (WOR-3791).

``crates/starbreaker-nodes/src/palette.rs`` is the Rust port of ``_ensure_palette_group``. Its test
``tests/palette.rs`` reads the same ``palette_group.json``: the records, and the group that both must give.
After a change to the group, write the file again with ``python3 tests/test_palette_group_parity.py --write``
and port the change.
"""

from __future__ import annotations

import json
import sys
import types
import unittest
import unittest.mock
from pathlib import Path
from typing import Any

import fake_nodes

bpy = fake_nodes.install()

from starbreaker_addon.manifest import PaletteRecord  # noqa: E402
from starbreaker_addon.runtime.importer.palette import PaletteMixin  # noqa: E402

FIXTURE = Path(__file__).resolve().parents[2] / "crates" / "starbreaker-nodes" / "tests" / "fixtures" / "palette_group.json"


class _Importer(PaletteMixin):
    package = types.SimpleNamespace(package_name="Test Ship")

    def _palette_scope(self, palette: PaletteRecord) -> str:
        return "0a1b2c"

    def _image_node(self, nodes: Any, path: str | None, **_kwargs: Any) -> Any:
        if path is None or not path.endswith(".png"):
            return None  # the export has no such file
        return nodes.new("ShaderNodeTexImage")

    def _ensure_tint_decal_adaptor_group(self) -> Any:
        """Only its sockets: the group itself is in ``fixed_groups.json``."""
        tree = bpy.data.node_groups.new("SB_Tint_Decal_Adaptor", "ShaderNodeTree")
        for name in ("Image", "Decal Red Tint", "Decal Green Tint", "Decal Blue Tint"):
            tree.interface.new_socket(name=name, in_out="INPUT", socket_type="NodeSocketColor")
        tree.interface.new_socket(name="Color", in_out="OUTPUT", socket_type="NodeSocketColor")
        tree.interface.new_socket(name="Alpha", in_out="OUTPUT", socket_type="NodeSocketFloat")
        return tree


def summary(record: dict[str, Any]) -> dict[str, Any]:
    empty_file = {"node_groups": fake_nodes.NodeGroups(), "objects": []}
    with unittest.mock.patch.multiple(bpy.data, create=True, **empty_file):
        tree = _Importer()._ensure_palette_group(PaletteRecord.from_value(record))
        number = {id(node): index for index, node in enumerate(tree.nodes)}

        def value(node: Any) -> Any:
            if node.bl_idname not in ("ShaderNodeRGB", "ShaderNodeValue"):
                return None
            default = node.outputs[0].default_value
            return default if isinstance(default, float) else list(default)

        converter = next((node for node in tree.nodes if node.name == "DecalConverter"), None)
        return {
            "name": tree.name,
            "signature": tree["starbreaker_palette_signature"],
            "sockets": [[item.name, item.in_out, item.socket_type] for item in tree.interface.items_tree],
            "nodes": [[node.bl_idname, node.label, value(node)] for node in tree.nodes],
            "tints": [list(s.default_value) for s in converter.inputs if s.name.endswith("Tint")] if converter else [],
            "links": sorted(
                [number[id(link.from_node)], link.from_socket.name, number[id(link.to_node)], link.to_socket.name]
                for link in tree.links
            ),
        }


class PaletteGroupParityTests(unittest.TestCase):
    maxDiff = None

    def test_the_group_is_the_one_that_the_exporter_test_reads(self) -> None:
        for case in json.loads(FIXTURE.read_text(encoding="utf-8")):
            with self.subTest(palette=case["record"]["id"]):
                self.assertEqual(json.loads(json.dumps(summary(case["record"]))), case["group"])


if __name__ == "__main__":
    if "--write" in sys.argv:
        cases = [{"record": case["record"], "group": summary(case["record"])} for case in json.loads(FIXTURE.read_text(encoding="utf-8"))]
        FIXTURE.write_text(json.dumps(cases, indent=1) + "\n", encoding="utf-8", newline="\n")
    else:
        unittest.main()
