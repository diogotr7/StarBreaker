"""A linked CharacterBuilder item gets the ship importer's decal offset limit (WOR-2310), in headless Blender.

`character_decal_offset_blender_probe.py` links a 34 mm mesh whose decal offset
modifier is at the exporter's 0.005 m; `link_item` must lower it to the template
limit (`runtime/decal_offset.py`), as the ship importer does for its clones.
Runs when `BLENDER_BIN` names Blender.
"""

from __future__ import annotations

import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from test_character_armour_blender import BLENDER, _run  # noqa: E402

TEMPLATE_CAP = 0.0005  # runtime/constants.py DECAL_OFFSET_TEMPLATE_CAP


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class CharacterDecalOffsetBlenderTests(unittest.TestCase):
    def test_linked_item_decal_offset_is_limited(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            out = _run("character_decal_offset_blender_probe.py", folder)
        self.assertLessEqual(out["strength"], TEMPLATE_CAP + 1e-9, out)

    def test_fresh_build_decal_offset_is_limited(self) -> None:
        # A fresh `character build` appends scene.blend (`scene_import`), not `link_item` (WOR-2317).
        with tempfile.TemporaryDirectory() as folder:
            out = _run("character_scene_decal_offset_blender_probe.py", folder)
        self.assertEqual(len(out["strength"]), 1, out)
        self.assertLessEqual(out["strength"][0], TEMPLATE_CAP + 1e-9, out)


if __name__ == "__main__":
    unittest.main()
