"""Going back to the authored paint after a colour-only paint gives the authored colours (WOR-3588).

Runs ``paint_back_blender_probe.py`` in headless Blender (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program). A colour-only paint recolours the materials
in place, also the decal copies of them. The way back found them by their unchanged identity and kept the paint's colours.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "paint_back_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class PaintBackBlenderTests(unittest.TestCase):
    maxDiff = None

    def test_each_switch_gives_the_colours_of_its_paint(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        self.assertEqual(report["clones"], 0, "a decal with its own surface needs no copy per host colour (WOR-3904)")
        # The surface and the decal of each part; the first also has a projected decal.
        authored = ["a", "a", "a", "b", "b"]
        self.assertEqual(report["steps"], {
            "import": authored,
            "paint c": ["c"] * 5,
            "authored after c": authored,
            "paint c again": ["c"] * 5,
            "paint d": ["d"] * 5,
            "back to c": ["c"] * 5,
            "authored after c, d, c": authored,
            "refresh under d": ["d"] * 4,
            "authored after refresh": ["a", "a", "b", "b"],
        })
        before, after = report["materials"]
        self.assertEqual(after, before, "the switches left extra materials")
        # Hull, the wing's surface, the wing's decal on the hull, a projected decal on that decal:
        # both decals follow the hull. No paint rebuilds or repaints the wing.
        self.assertEqual(report["foreign_host"], {
            "import": ["a", "b", "a", "a"],
            "authored again": ["a", "b", "a", "a"],
            "paint c": ["c", "b", "c", "c"],
            "authored after c": ["a", "b", "a", "a"],
            "authored after refresh": ["a", "a"],
            "host after refresh": [True],
        })


if __name__ == "__main__":
    unittest.main()
