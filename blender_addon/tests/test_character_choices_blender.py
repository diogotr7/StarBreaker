"""Face choices in an open scene (`character/choices_scene.py`, WOR-1671) in headless Blender.

`character_choices_probe.py` runs when `BLENDER_BIN` names Blender and
`STARBREAKER_CHOICES_PROBE` names, `os.pathsep`-separated, the package
`scene.blend` of a character exported with `--choices selected --style ...`,
the `character build --outfit --json` result of its bare head and one of it
wearing a helmet (same options; game data, never in the repository). An
optional fourth part is the output folder of the renders (default: a
temporary folder). Checks: a style swap is one undo step and the scalp
follows it, a pattern swap reaches only its target materials, the head-wear
rule holds with the helmet on and off, and three style renders differ.
"""

from __future__ import annotations

import os
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from test_character_armour_blender import BLENDER, _run  # noqa: E402

PROBE = os.environ.get("STARBREAKER_CHOICES_PROBE", "")


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
@unittest.skipUnless(PROBE, "STARBREAKER_CHOICES_PROBE is not set (game data)")
class CharacterChoicesBlenderTests(unittest.TestCase):
    def test_choices_on_an_exported_character(self) -> None:
        parts = PROBE.split(os.pathsep)
        with tempfile.TemporaryDirectory() as folder:
            out = _run("character_choices_probe.py", *parts[:3], parts[3] if len(parts) > 3 else folder)
        self.assertEqual(out["failures"], [])
        self.assertEqual(out["a_operator"], ["FINISHED"])
        self.assertEqual(out["a_undo"], out["a_before"])
        self.assertEqual(out["c_helmet_visible"], out["c_helmet_wanted"])


if __name__ == "__main__":
    unittest.main()
