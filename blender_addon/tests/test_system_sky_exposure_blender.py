"""Choosing a System Sky meters the view (WOR-2591), rendered in Blender.

Runs ``system_sky_exposure_blender_probe.py`` (skipped when Blender is not installed;
``BLENDER_BIN`` names the program). The sky keeps the game's radiance (strength 1.0) and
the view gets the game's auto exposure, as the Auto Exposure operator sets it.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "system_sky_exposure_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
#: Two renders of one flat sky differ by sample noise; the metering moves far less.
TOLERANCE_STOPS = 0.05


@unittest.skipUnless(BLENDER and Path(BLENDER).exists(), "requires Blender (set BLENDER_BIN)")
class SystemSkyExposureBlenderTests(unittest.TestCase):
    def test_choosing_a_system_sky_sets_the_game_auto_exposure(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE),
                 "--", directory, str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        print(json.dumps(report, indent=2))
        chosen = report["chosen"]
        self.assertEqual(chosen["world"], "fixture System Sky")
        self.assertEqual(chosen["sky_strength"], [1.0])
        self.assertEqual((chosen["view_transform"], chosen["look"]), ("Standard", "None"))
        self.assertGreater(chosen["stops"], 1.0, "a dim sky must be lifted")
        self.assertAlmostEqual(chosen["stops"], chosen["want_stops"], delta=TOLERANCE_STOPS)
        self.assertEqual(report["package_world_stops"], 3.0, "the package world must not meter")
