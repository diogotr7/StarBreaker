"""Rigid items on the character in the open scene (`character/gear_scene.py`, WOR-1447) in headless Blender.

`character_gear_blender_probe.py` (synthetic package, runs when `BLENDER_BIN`
names Blender): two copies of one rifle on two bones (one on a turned bone, at
the bone's head times `local_transform_sc`), a magazine on the rifle's helper,
a sight whose loadout parent has no package child on the rifle's helper, the
rifle following its bone in a pose, a backpack that takes the rifle onto a node
of its mesh (the same rifle object), and the rifles taken off with nothing left.

`character_gear_export_probe.py` (game data, runs when also
`STARBREAKER_GEAR_EXPORT` names the export root of the `character build`
results listed in the probe's doc): each outfit change in an open scene puts
each rigid item and loadout part where a fresh export of that outfit has it.
"""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from test_character_armour_blender import BLENDER, _run  # noqa: E402

EXPORT = os.environ.get("STARBREAKER_GEAR_EXPORT", "")


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class CharacterGearBlenderTests(unittest.TestCase):
    def test_rigid_items_on_a_synthetic_character(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            out = _run("character_gear_blender_probe.py", folder)
        self.assertEqual(out["objects"], ["mag@rifle@chest", "rifle@chest", "rifle@hips", "sight@rifle@chest"])
        self.assertEqual(out["rifle_parent"], ["syn_armature", "BONE", "Chest"])
        self.assertTrue(out["chest_turned"])
        self.assertTrue(out["rifle_at_bone_head_times_local"])
        self.assertTrue(out["two_rifles_apart"])  # one mesh asset, two objects
        self.assertEqual(out["mag_parent"], "mag_helper")
        self.assertEqual(out["sight_parent"], "optic_helper")  # its loadout parent (a rail) has no child
        self.assertEqual(out["refreshed"], ["mag", "rifle", "rifle", "sight"])
        self.assertTrue(out["follows_pose"])
        self.assertTrue(out["rifle_kept"])
        self.assertEqual(out["rifle_on_pack"], ["wep_node", "OBJECT"])
        self.assertTrue(out["rifle_at_node_times_local"])
        self.assertEqual(out["mag_still_on_rifle"], "mag_helper")
        self.assertEqual(out["after_off"], ["pack"])
        self.assertEqual(out["removed_objects"], 12)
        self.assertEqual(out["orphans"], [])

    @unittest.skipUnless(EXPORT, "STARBREAKER_GEAR_EXPORT is not set (game data)")
    def test_outfit_changes_equal_fresh_exports(self) -> None:
        out = _run("character_gear_export_probe.py", EXPORT)
        self.assertEqual(out["faults"], [])
        self.assertGreater(out["compared"], 0)
        # The backpack takes the rifle 25 cm back. The other core keeps it where it was: the
        # medium and heavy cores give the back port bone one rest in the game data (checked
        # 11 Dec 2026), so a core swap only proves that the rifle stays on the new core.
        self.assertGreater(out["moved"]["b"], 0.05)
        self.assertIn("c", out["moved"])


if __name__ == "__main__":
    unittest.main()
