"""The parts of ``scripts/fleet_compare.py`` (WOR-4017) that need no Blender and no exporter."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "scripts"))
from fleet_compare import named_children, paint_classes, paint_rows, source_groups, still_counts, test_paints  # noqa: E402

test_paints.__test__ = False  # not a test

VARIANTS = [
    {"palette_id": "palette/a", "subgeometry_tag": "Paint_A", "equipped": True, "exterior_material_sidecar": "a.json"},
    {"palette_id": "palette/b", "subgeometry_tag": "Paint_B", "equipped": False, "exterior_material_sidecar": None, "parts": [{"children": [1, 2]}, {"children": [5]}]},
    {"palette_id": "palette/c", "subgeometry_tag": "Paint_C", "equipped": False, "exterior_material_sidecar": "c.json"},
]


def snapshot(colour: float, material: str, palette: str) -> dict:
    """A hull and part 1, which the paint names, and part 3, which it does not name."""
    ref = f"@Material:{colour}{material}{palette}"  # a reference is a digest of the content

    def obj(child):
        custom = {"starbreaker_palette_id": palette} | ({} if child is None else {"starbreaker_scene_child": child})
        return {"type": "MESH", "data": None, "modifiers": [], "settings": {}, "custom": custom, "slots": [{"material": ref}]}
    return {"blend": "/x/Packages/Ship/scene.blend", "content": {"objects": {"hull": obj(None), "wing": obj(1), "seat": obj(3)}},
            "table": {ref: {"name": material, "custom": {"palette": palette}, "tree": {"colour": colour}}}}


class FleetCompareTests(unittest.TestCase):
    def test_one_paint_with_its_own_mtl_and_one_with_colours_only(self) -> None:
        self.assertEqual({name: row["palette_id"] for name, row in test_paints(VARIANTS).items()},
                         {"paint_mtl": "palette/c", "paint_colours": "palette/b"})
        self.assertEqual(test_paints(VARIANTS[:1]), {})
        self.assertEqual(named_children(VARIANTS, "palette/b"), {1, 2, 5})

    def test_the_class_of_a_paint_comes_from_the_tag_that_it_gives(self) -> None:
        query = "2 record(s) matched.\nEntityClassDefinition.Paint_100i_Fleetweek_Blue\tPaint_100i @Paint_100i_FW_Blue\n"
        self.assertEqual(paint_classes(query), {"paint_100i_fw_blue": "Paint_100i_Fleetweek_Blue"})

    def test_a_paint_compares_what_is_drawn_and_not_names(self) -> None:
        fresh = snapshot(0.1, "Paint", "palette/a")
        self.assertEqual(paint_rows(fresh, snapshot(0.1, "Paint of the table", "palette/b"), {1}), ([], 0))
        rows, kept = paint_rows(fresh, snapshot(0.2, "Paint", "palette/a"), {1})
        self.assertEqual(([row["where"].split("/")[1] for row in rows], kept), (["hull", "wing"], 1))

    def test_a_change_of_the_new_way_only_keeps_the_old_snapshots(self) -> None:
        old = {"made_from": {"commit": "1", "addon": "a", "exporter": "e", "writer": "w"}}
        now = {"commit": "2", "addon": "a", "exporter": "e", "writer": "x"}
        self.assertTrue(still_counts(old, now, "own"))
        self.assertFalse(still_counts(old, now, "new"))
        self.assertFalse(still_counts(old, now | {"addon": "b"}, "paints"))
        self.assertFalse(still_counts(old | {"why": "the export failed"}, now, "own"))
        self.assertFalse(still_counts(None, now, "own"))

    def test_each_source_file_is_in_one_group_and_tests_in_none(self) -> None:
        tree = "\n".join(f"100644 blob {number}\t{path}" for number, path in enumerate((
            "blender_addon/starbreaker_addon/palette.py", "blender_addon/tests/test_a.py", "crates/starbreaker-nodes/src/emit.rs",
            "crates/starbreaker-3d/src/pipeline/blend_assembly/rig.rs", "crates/starbreaker-3d/src/pipeline/blend_assembly.rs", "docs/a.md")))
        self.assertEqual({name: len(files) for name, files in source_groups(tree).items()}, {"addon": 1, "writer": 2, "exporter": 1})


if __name__ == "__main__":
    unittest.main()
