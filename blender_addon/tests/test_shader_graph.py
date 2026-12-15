"""Shader graph contract v3: the add-on reader against the shared fixtures.

The Rust side runs the same files
(``crates/starbreaker-shadergraph/tests/contract_fixtures.rs``). Both must read
every file in ``valid/`` and refuse every case in ``invalid_cases.json`` with
the code that the case names. A case is ``valid/full.json`` with one change
(``set``, ``delete`` or ``append`` at ``path``), or a whole ``document``.
"""

from __future__ import annotations

import copy
import importlib.util
import json
import sys
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
FIXTURES = ADDON_ROOT.parent / "crates" / "starbreaker-shadergraph" / "tests" / "fixtures" / "contract_v11"
_SPEC = importlib.util.spec_from_file_location(
    "sb_shader_graph", ADDON_ROOT / "starbreaker_addon" / "runtime" / "shader_graph.py"
)
shader_graph = importlib.util.module_from_spec(_SPEC)
sys.modules["sb_shader_graph"] = shader_graph
_SPEC.loader.exec_module(shader_graph)


def _read(path: Path):
    return json.loads(path.read_text(encoding="utf-8"))


def _apply(case: dict, full: dict):
    if "document" in case:
        return copy.deepcopy(case["document"])
    doc = copy.deepcopy(full)
    path = case["path"]
    if "append" in case:
        target = doc
        for key in path:
            target = target[key]
        target.append(case["append"])
        return doc
    parent = doc
    for key in path[:-1]:
        parent = parent[key]
    if "set" in case:
        parent[path[-1]] = case["set"]
    else:
        del parent[path[-1]]
    return doc


class ContractFixtureTests(unittest.TestCase):
    def test_valid_fixtures_are_read(self) -> None:
        paths = sorted((FIXTURES / "valid").glob("*.json"))
        self.assertEqual(len(paths), 10)
        for path in paths:
            with self.subTest(path.name):
                graph = shader_graph.load_graph(path)
                self.assertEqual(graph.contract_version, shader_graph.CONTRACT_VERSION)

    def test_invalid_cases_are_refused_with_their_code(self) -> None:
        full = _read(FIXTURES / "valid" / "full.json")
        seen = set()
        for case in _read(FIXTURES / "invalid_cases.json"):
            with self.subTest(case["name"]):
                with self.assertRaises(shader_graph.GraphError) as raised:
                    shader_graph.parse_graph(_apply(case, full))
                self.assertEqual(raised.exception.code, case["code"], str(raised.exception))
                seen.add(raised.exception.code)
        self.assertEqual(seen, set(shader_graph.ERROR_CODES))

    def test_text_that_is_not_json_is_malformed(self) -> None:
        for text in ("{", '{"contract_version": NaN}', '{"contract_version": 1e999}'):
            with self.assertRaises(shader_graph.GraphError) as raised:
                shader_graph.parse_graph_text(text)
            self.assertEqual(raised.exception.code, "malformed")

    def test_all_ops_fixture_uses_each_operation(self) -> None:
        doc = _read(FIXTURES / "valid" / "all_ops.json")
        self.assertEqual({op["op"] for op in doc["ops"]}, set(shader_graph.OPERATIONS))


class LoadedGraphTests(unittest.TestCase):
    def test_full_fixture_content(self) -> None:
        graph = shader_graph.load_graph(FIXTURES / "valid" / "full.json")
        self.assertEqual((graph.family, graph.variant_key), ("Synthetic", "full"))
        self.assertEqual([r.name for r in graph.regions], ["Test Tint", "Test Layer"])
        entry = graph.inputs[2]
        self.assertEqual((entry.input_class, entry.value_type, entry.entry, entry.part), ("palette_entry", "vector", 0, "diffuse"))
        second = graph.ops[3]
        self.assertEqual((second.op, second.region), ("call", "Test Layer"))
        self.assertEqual(second.args[0], shader_graph.Ref("op", "first", "Colour"))
        self.assertEqual(second.args[2], shader_graph.Ref("float", 0.25))
        self.assertEqual(graph.outputs["reflectance"], shader_graph.Ref("float", 0.125))
        self.assertEqual(graph.lighting_type, "standard")

    def test_a_decal_part_is_a_vector(self) -> None:
        full = _read(FIXTURES / "valid" / "full.json")
        decal = shader_graph.load_graph(FIXTURES / "valid" / "full.json").inputs[10]
        self.assertEqual((decal.input_class, decal.value_type, decal.entry, decal.part), ("palette_entry", "vector", 3, "decal"))
        full["inputs"][10]["type"] = "float"
        with self.assertRaises(shader_graph.GraphError) as raised:
            shader_graph.parse_graph(full)
        self.assertEqual(raised.exception.code, "type_mismatch")

    def test_a_file_of_version_2_is_refused(self) -> None:
        full = _read(FIXTURES / "valid" / "full.json")
        full["contract_version"] = 2
        with self.assertRaises(shader_graph.GraphError) as raised:
            shader_graph.parse_graph(full)
        self.assertEqual(raised.exception.code, "unknown_version")


if __name__ == "__main__":
    unittest.main()
