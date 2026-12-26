"""A piece that a swap puts on has its own palette (WOR-3856), with `bpy` stubbed.

The material refresh reads the palette from the object property `starbreaker_palette_id`, as the
exporter writes it. A swap wrote it only in the instance JSON, so a jacket or an undersuit with its
own palette got the default colours.
"""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path
from types import ModuleType
from unittest.mock import MagicMock, patch

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
PACKAGE = "starbreaker_addon.character"
PALETTE = "starbreaker_palette_id"


def _load_armour_scene():
    packages = {}
    for name, path in (("starbreaker_addon", ADDON), ("starbreaker_addon.runtime", ADDON / "runtime"), (PACKAGE, ADDON / "character")):
        packages[name] = ModuleType(name)
        packages[name].__path__ = [str(path)]
    stubs = {**packages, "bpy": MagicMock(), "mathutils": MagicMock()}
    for name in ("armour", "body_shape_scene", "choices", "gear_scene", "picture"):
        stubs[f"{PACKAGE}.{name}"] = MagicMock()
        setattr(packages[PACKAGE], name, stubs[f"{PACKAGE}.{name}"])
    stubs["starbreaker_addon.runtime.decal_offset"] = MagicMock()
    with patch.dict(sys.modules, stubs):
        spec = importlib.util.spec_from_file_location(f"{PACKAGE}.armour_scene", ADDON / "character" / "armour_scene.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


class PiecePaletteTests(unittest.TestCase):
    def setUp(self):
        self.scene = _load_armour_scene()

    def test_a_new_piece_has_the_palette_of_its_item(self):
        obj: dict = {}
        self.scene._stamp(obj, {}, {"object": "syn_jacket", "mesh_asset": "Data/syn.blend", "palette_id": "palette/syn"})
        self.assertEqual(obj[PALETTE], "palette/syn")

    def test_a_restyled_piece_does_not_keep_the_old_palette(self):
        obj = {PALETTE: "palette/old"}
        self.scene._stamp(obj, {}, {"object": "syn_jacket", "mesh_asset": "Data/syn.blend", "palette_id": None})
        self.assertNotIn(PALETTE, obj)


if __name__ == "__main__":
    unittest.main()
