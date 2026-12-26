"""The names of the depth input that the Parallax control sets (WOR-3918). The control itself runs in Blender:
``paint_settings_blender_probe.py``."""

from __future__ import annotations

import ast
import json
import unittest
from pathlib import Path

ADDON = Path(__file__).resolve().parents[1]
CONSTANTS = ADDON / "starbreaker_addon" / "runtime" / "constants.py"  # it needs mathutils: read, not imported
TABLES = ADDON.parent / "crates" / "starbreaker-shadergraph" / "data"


def packed_fields(value, factor: str):
    """The name of each packed field that has only ``factor`` in it."""
    if isinstance(value, dict):
        if value.get("factors") == [factor]:
            yield value["name"]
        value = list(value.values())
    if isinstance(value, list):
        for item in value:
            yield from packed_fields(item, factor)


def constant(name: str):
    for line in ast.parse(CONSTANTS.read_text(encoding="utf-8")).body:
        if isinstance(line, ast.Assign) and line.targets[0].id == name:
            return ast.literal_eval(line.value)
    raise KeyError(name)


class DepthInputTests(unittest.TestCase):
    def test_the_names_are_those_of_the_binding_tables(self) -> None:
        names, others = set(), set()
        for path in sorted(TABLES.glob("*.json")):
            table = json.loads(path.read_text(encoding="utf-8"))
            scale = table.get("parallax_scale")
            if scale is not None:
                names |= {scale, *packed_fields(table, f"param.{scale}")}
            others |= {field["name"] for field in all_fields(table) if field["factors"] != [f"param.{scale}"]}
        self.assertEqual(names, set(constant("PARALLAX_DEPTH_INPUTS")))
        self.assertFalse(names & others, "another input has the name of a depth")


def all_fields(value):
    if isinstance(value, dict):
        if "factors" in value and "name" in value:
            yield value
        value = list(value.values())
    if isinstance(value, list):
        for item in value:
            yield from all_fields(item)


if __name__ == "__main__":
    unittest.main()
