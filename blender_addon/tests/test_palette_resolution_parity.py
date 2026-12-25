"""The add-on and the exporter give a surface the same palette (WOR-3791).

The fixture holds the answers. ``scene_palettes.rs`` in ``crates/starbreaker-3d`` reads it too: a change of
the rules in ``palette.py`` changes the fixture, and then the exporter's test fails until it follows."""

from __future__ import annotations

import json
import types
import unittest
from pathlib import Path

import fake_nodes

fake_nodes.install()

from starbreaker_addon.manifest import PaletteRecord  # noqa: E402
from starbreaker_addon.palette import resolved_palette_id  # noqa: E402

FIXTURE = Path(__file__).resolve().parents[2] / "crates" / "starbreaker-3d" / "tests" / "fixtures" / "palette_resolution.json"


class PaletteResolutionParityTests(unittest.TestCase):
    def test_a_request_gets_the_palette_of_the_fixture(self) -> None:
        for name, package in json.loads(FIXTURE.read_text(encoding="utf-8"))["packages"].items():
            palettes = {record["id"]: PaletteRecord.from_value(record) for record in package["palettes"]}
            root = types.SimpleNamespace(palette_id=package["equipped"])
            bundle = types.SimpleNamespace(palettes=palettes, paints={}, scene=types.SimpleNamespace(root_entity=root))
            for request, paint, wanted in package["cases"]:
                with self.subTest(package=name, request=request, paint=paint):
                    self.assertEqual(resolved_palette_id(bundle, request, paint), wanted)


if __name__ == "__main__":
    unittest.main()
