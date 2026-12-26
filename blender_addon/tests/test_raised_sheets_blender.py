"""An opaque sheet 6 mm above a panel casts no shadow; other parts keep theirs (WOR-3324).

Runs ``raised_sheets_blender_probe.py`` in headless Blender (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program). A snap Blender has its own ``/tmp``: set
``TMPDIR`` to a folder under your home.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "raised_sheets_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class RaisedSheetTests(unittest.TestCase):
    def test_only_the_sheet_loses_its_shadow(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=300,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        before, after = report["before"], report["after"]
        self.assertGreater(before["lit_panel"], 0.05)
        self.assertLess(before["beside_sheet"], 0.01 * before["lit_panel"])  # the dark line
        self.assertAlmostEqual(after["beside_sheet"], after["lit_panel"], delta=0.01 * after["lit_panel"])
        for place in ("beside_plate", "ground_behind_panel"):  # these shadows stay
            self.assertLess(after[place], 0.01 * after["lit_panel"], place)
        for place in ("sheet", "lit_panel", "lit_ground"):
            self.assertAlmostEqual(after[place], before[place], delta=0.01 * before[place], msg=place)
        self.assertEqual((report["cleared"], report["again"]), (1, 1))
        self.assertTrue(report["same_materials"])
        self.assertEqual(report["changed_slots"], [1])
        self.assertTrue(report["mesh_materials_kept"])
        self.assertTrue(report["ground_kept"])
        self.assertIsNone(report["copy_identity"])
        self.assertEqual(report["new_small_object"], [1], "a new object is read in its own scale")


if __name__ == "__main__":
    unittest.main()
