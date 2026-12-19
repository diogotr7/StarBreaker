"""``SB_MissingData`` in Blender: the marker shows the camera magenta and lights nothing.

Runs ``missing_data_blender_probe.py`` in headless Blender (skipped when Blender is
not installed; ``BLENDER_BIN`` names the program). WOR-1415: an emission marker lit
a whole interior magenta in Cycles.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "missing_data_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class MissingDataBlenderTests(unittest.TestCase):
    def test_the_marker_shows_the_camera_and_lights_nothing(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        rows = report["rows"]
        for got, want in zip(rows["marker"], (1.0, 0.0, 1.0)):
            self.assertAlmostEqual(got, want, delta=1e-3, msg=f"marker {rows['marker']} (Blender {report['blender']})")
        for got in rows["floor"]:
            self.assertAlmostEqual(got, 0.0, delta=1e-4, msg=f"floor {rows['floor']} (Blender {report['blender']})")


if __name__ == "__main__":
    unittest.main()
