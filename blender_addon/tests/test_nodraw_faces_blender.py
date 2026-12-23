"""NoDraw faces do not cover an opaque face that lies exactly on them (WOR-3495).

Runs ``nodraw_faces_blender_probe.py`` in headless Blender (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program).
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "nodraw_faces_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
MODIFIER = "StarBreaker NoDraw Faces"


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class NoDrawFacesBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            if not result.is_file():
                raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
            cls.report = json.loads(result.read_text(encoding="utf-8"))

    def test_the_plate_under_a_nodraw_sheet_is_drawn(self) -> None:
        self.assertEqual(self.report["hidden"]["faces"], ["plate"])
        self.assertEqual(self.report["hidden"]["pixel"], [1.0, 0.0, 0.0])

    def test_the_mesh_keeps_its_faces_and_a_refresh_adds_no_second_modifier(self) -> None:
        self.assertEqual(self.report["hidden"]["source_faces"], 2)
        self.assertEqual(self.report["hidden"]["modifiers"], {"hull": [MODIFIER], "clean": []})

    def test_the_faces_follow_the_paint(self) -> None:
        self.assertEqual(self.report["other_paint"]["faces"], ["stencil in another paint"])
        self.assertEqual(self.report["all_drawn"]["faces"], ["stencil in another paint", "plate"])
        self.assertEqual(self.report["all_drawn"]["modifiers"]["hull"], [])


if __name__ == "__main__":
    unittest.main()
