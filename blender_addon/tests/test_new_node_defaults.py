"""The nodes that the add-on and the exporter both write have the same unused values (WOR-3709).

The exporter writes the values of Blender 5.1. ``fake_nodes`` gives a new node those of 5.3."""

from __future__ import annotations

import ast
import json
import re
import unittest
import unittest.mock
from pathlib import Path

import fake_nodes

bpy = fake_nodes.install()

from starbreaker_addon.runtime import node_utils  # noqa: E402
from starbreaker_addon.runtime.importer import graph_emit, to_principled  # noqa: E402

ADDON_ROOT = Path(__file__).resolve().parents[1]
CATALOGUE = ADDON_ROOT.parent / "crates" / "starbreaker-nodes" / "data" / "node_catalogue.json"
#: The modules whose groups the exporter also writes (``scripts/dump_node_data.py`` and ``crates/starbreaker-nodes``).
SHARED_WITH_THE_EXPORTER = (
    "graph_emit", "graph_emit_mip", "graph_emit_pixel", "missing_data", "projected_decal_nodes",
    "relief_pom_game_tangent", "specular_fresnel", "to_principled", "emission_gate", "palette",
)


class NewNodeDefaultsTests(unittest.TestCase):
    def setUp(self) -> None:
        fake_nodes.install(self)

    def test_the_values_are_those_of_the_node_catalogue(self) -> None:
        nodes = json.loads(CATALOGUE.read_text(encoding="utf-8"))["nodes"]

        def default(node: str, identifier: str) -> float:
            return next(s["default"]["value"] for s in nodes[node]["inputs"] if s["identifier"] == identifier)

        self.assertEqual(node_utils.MIX_FACTOR_DEFAULT, default("ShaderNodeMix", "Factor_Float"))
        self.assertAlmostEqual(
            node_utils.SUBSURFACE_SCALE_DEFAULT, default("ShaderNodeBsdfPrincipled", "Subsurface Scale"), places=6)

    def test_the_catalogue_has_each_node_type_that_the_code_names(self) -> None:
        """The dump script makes a node of each: a name that is no type stops it (WOR-4113)."""
        # Only this function and its pattern: the script itself loads in Blender only.
        script = ast.parse((ADDON_ROOT / "scripts" / "dump_node_data.py").read_text(encoding="utf-8"))
        script.body = [item for item in script.body if getattr(item, "name", None) == "used_node_types"
                       or isinstance(item, ast.Assign) and getattr(item.targets[0], "id", None) == "_NODE_TYPE"]
        names = {"ast": ast, "re": re, "ADDON_ROOT": ADDON_ROOT}
        exec(compile(script, "dump_node_data.py", "exec"), names)
        self.assertEqual(names["used_node_types"](), sorted(json.loads(CATALOGUE.read_text(encoding="utf-8"))["nodes"]))

    def test_a_group_has_the_unused_values_of_blender_5_1(self) -> None:
        mixes = principled = 0
        for lighting_type in to_principled._BUILDERS:
            tree = to_principled.ensure_to_principled_group(lighting_type)
            for node in tree.nodes:
                with self.subTest(lighting_type=lighting_type, node=node.name):
                    if node.bl_idname == "ShaderNodeMix" and not node.inputs[0].is_linked:
                        mixes += 1
                        self.assertEqual(node.inputs[0].default_value, 0.5)
                    if node.bl_idname == "ShaderNodeBsdfPrincipled" and node.subsurface_method != "RANDOM_WALK_SKIN":
                        principled += 1
                        self.assertEqual(node.inputs["Subsurface Weight"].default_value, 0.0)
                        self.assertEqual(node.inputs["Subsurface Scale"].default_value, 0.05)
                        self.assertEqual(node.subsurface_method, "RANDOM_WALK_LEGACY")
        self.assertTrue(mixes and principled)
        body = graph_emit._Body(bpy.data.node_groups.new("group", "ShaderNodeTree"), {}, {}, None)
        self.assertEqual(body.node("ShaderNodeMix", data_type="VECTOR").inputs[0].default_value, 0.5)

    def test_blender_5_1_has_no_legacy_method(self) -> None:
        tree = bpy.data.node_groups.new("group", "ShaderNodeTree")
        new = type(tree.nodes).new

        def of_5_1(nodes, node_type):
            node = new(nodes, node_type)
            del node.bl_rna.properties["subsurface_method"].enum_items["RANDOM_WALK_LEGACY"]
            return node

        with unittest.mock.patch.object(type(tree.nodes), "new", of_5_1):
            node = node_utils.new_node(tree.nodes, "ShaderNodeBsdfPrincipled")
        self.assertEqual(node.subsurface_method, "RANDOM_WALK")

    def test_a_module_that_the_exporter_follows_makes_these_nodes_with_the_helper(self) -> None:
        plain = re.compile(r"nodes\.new\(\s*\"(ShaderNodeMix|ShaderNodeBsdfPrincipled)\"")
        for name in SHARED_WITH_THE_EXPORTER:
            with self.subTest(module=name):
                source = (ADDON_ROOT / "starbreaker_addon" / "runtime" / "importer" / f"{name}.py").read_text(encoding="utf-8")
                self.assertEqual(plain.findall(source), [])

    def test_no_material_makes_a_plain_principled_node(self) -> None:
        for path in (ADDON_ROOT / "starbreaker_addon" / "runtime" / "importer").glob("*.py"):
            with self.subTest(module=path.stem):
                self.assertNotRegex(path.read_text(encoding="utf-8"), r"nodes\.new\(\s*\"ShaderNodeBsdfPrincipled\"")


if __name__ == "__main__":
    unittest.main()
