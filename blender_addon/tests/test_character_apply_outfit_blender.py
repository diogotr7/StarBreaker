"""A build result changes the outfit block as one undo step (`armour_ops.apply_outfit`, WOR-1723) in headless Blender.

Runs `character_apply_outfit_probe.py` when `BLENDER_BIN` names Blender (else
skipped): on a synthetic package and catalogue, a synthetic result that wears
`syn_suit` fills the slot row (with the garment's anchor bone) and puts the
garment in the scene; one `ed.undo` gives back the previous block and takes the
garment out again.
"""

from __future__ import annotations

import json
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).with_name("character_apply_outfit_probe.py")
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class CharacterApplyOutfitBlenderTests(unittest.TestCase):
    def test_result_changes_the_block_as_one_undo_step(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            done = subprocess.run(
                [str(BLENDER), "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", folder],
                capture_output=True, text=True, timeout=300,
            )
        line = next((r for r in done.stdout.splitlines() if r.startswith("RESULT ")), None)
        self.assertIsNotNone(line, done.stdout[-3000:] + done.stderr[-3000:])
        out = json.loads(line[len("RESULT "):])
        port = "body_itemport/Syn_Undersuit"
        self.assertEqual(out["before"], [[port, None, ""]])
        self.assertFalse(out["suit_before"])
        self.assertEqual(out["message"], "Not worn: syn_hat (synthetic cause).")
        self.assertEqual(out["after"], [[port, "syn_suit", "Hips"]])
        self.assertTrue(out["suit_after"])
        self.assertTrue(out["undo_poll"])
        self.assertTrue(out["after_undo_equal"])  # one undo: the block before the result
        self.assertFalse(out["suit_after_undo"])


if __name__ == "__main__":
    unittest.main()
