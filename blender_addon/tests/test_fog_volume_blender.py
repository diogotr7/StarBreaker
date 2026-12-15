"""Fog volume density in Blender matches the engine's density function (WOR-1957).

Runs ``fog_volume_blender_probe.py`` in headless Blender (skipped when Blender is not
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

PROBE = Path(__file__).resolve().parent / "fog_volume_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class FogVolumeBlenderTests(unittest.TestCase):
    def test_density_matches_the_engine_function(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=900,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        rows = report["rows"]
        self.assertEqual(len(rows), 256)
        self.assertTrue(any(row["want"] == 0.0 for row in rows) and any(row["want"] > 0.0 for row in rows))
        wrong = [f"{row['case']}: got {row['got']:.5f}, want {row['want']:.5f}"
                 for row in rows if abs(row["got"] - row["want"]) > 1e-3]
        self.assertEqual(wrong, [], f"Blender {report['blender']}")

if __name__ == "__main__":
    unittest.main()
