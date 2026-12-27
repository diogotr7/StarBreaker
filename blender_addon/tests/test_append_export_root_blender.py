"""An appended ship knows its export folder, in Blender (WOR-4080).

Runs ``append_export_root_blender_probe.py`` in headless Blender (skipped when Blender is not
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

import blender_user_config

PROBE = Path(__file__).resolve().parent / "append_export_root_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class AppendExportRootBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", directory],
                capture_output=True, text=True, timeout=600, env=blender_user_config.env(Path(directory) / "config"),
            )
            result = Path(directory) / "result.json"
            if not result.is_file():
                raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
            cls.report = json.loads(result.read_text(encoding="utf-8"))

    def test_each_appended_ship_refreshes_from_its_own_export(self) -> None:
        for way in ("by_collection", "by_objects", "by_script"):
            with self.subTest(way=way):
                self.assertEqual(self.report[way], [{"export": "one", "meshes": 1}, {"export": "two", "meshes": 1}])

    def test_the_open_export_does_not_take_a_ship_of_another_export(self) -> None:
        self.assertEqual(self.report["into_the_other_export"], [{"export": "two", "meshes": 1}])

    def test_without_the_event_the_ship_does_not_know_its_export(self) -> None:
        self.assertIn("Cannot tell which export", self.report["without_the_event"][0].get("error", ""))


if __name__ == "__main__":
    unittest.main()
