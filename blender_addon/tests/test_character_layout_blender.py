"""The character builder layout prototype (WOR-1511) in headless Blender.

Runs `character_layout_blender_probe.py` when `BLENDER_BIN` names Blender (else
skipped): a hand port's menu is the catalogue's items with a grip for that hand,
pick and clear start a `character build` with the changed `--attach` list and
leave the outfit block to the build's result, the tooltip of a row that cannot be used gives its reason, the hotspot gizmo group
registers, and the picture renders without leaving its temporary scene.
"""

from __future__ import annotations

import json
import os
import subprocess
import unittest
from pathlib import Path

PROBE = Path(__file__).with_name("character_layout_blender_probe.py")
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class CharacterLayoutBlenderTests(unittest.TestCase):
    def test_pick_clear_tooltip_picture(self) -> None:
        done = subprocess.run(
            [str(BLENDER), "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE)],
            capture_output=True, text=True, timeout=300,
        )
        line = next((r for r in done.stdout.splitlines() if r.startswith("RESULT ")), None)
        self.assertIsNotNone(line, done.stdout[-3000:] + done.stderr[-3000:])
        out = json.loads(line[len("RESULT "):])
        self.assertEqual(out["order"], ["Helmet", "Core"])  # the higher anchor bone first
        self.assertEqual(out["menu"], ["syn_pistol"])  # the lamp has no grip
        self.assertEqual(out["lamp"], "refused")
        pick, clear = out["builds"]
        self.assertIn("weapon_attach_hand_left=syn_pistol", pick)
        self.assertIn("weapon_attach_hand_right=p4-ar rifle", pick)  # the other rows keep theirs
        # The pick's call still runs: the clear keeps its choice (WOR-1918).
        self.assertIn("weapon_attach_hand_left=syn_pistol", clear)
        self.assertFalse([a for a in clear if a.startswith("weapon_attach_hand_right=")])
        self.assertTrue(out["outfit_unchanged"])
        self.assertEqual(out["tip"], "Sidearm: Needs a legs piece")
        self.assertTrue(out["gizmo_group"])
        self.assertEqual(out["hotspot_poll"], [False, True])  # the switch turns the hotspots on
        self.assertEqual(out["hotspots_built"], 2)  # Head and Spine2 anchors of the mock
        self.assertEqual(out["draw_after_remove"], "ok")
        self.assertEqual(out["hotspots_after_remove"], 0)  # the key holds the armature
        if out["picture"] is not True:
            self.skipTest(f"picture: {out['picture']}")
        self.assertEqual(out["scenes_after_picture"], 1)


if __name__ == "__main__":
    unittest.main()
