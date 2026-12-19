"""Choosing a System Sky in Blender (WOR-2621): no auto exposure; the Star Lamp lights a sunless scene.

Runs ``system_sky_exposure_blender_probe.py`` (skipped when Blender is not installed;
``BLENDER_BIN`` names the program). The sky keeps the game's radiance (strength 1.0) and
the Colour Management exposure stays as set: auto exposure is the Auto Exposure operator's
own action. A scene without a sun lamp gets the Star Lamp; one with a sun keeps its state.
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


@unittest.skipUnless(BLENDER and Path(BLENDER).exists(), "requires Blender (set BLENDER_BIN)")
class SystemSkyExposureBlenderTests(unittest.TestCase):
    def test_choosing_a_system_sky_keeps_exposure_and_lights_a_sunless_scene(self) -> None:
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
        no_sun = report["no_sun"]
        self.assertEqual(no_sun["world"], "fixture System Sky")
        self.assertEqual(no_sun["sky_strength"], [1.0])
        self.assertEqual(no_sun["stops"], 0.0, "choosing a system must not run auto exposure")
        self.assertTrue(no_sun["star_lamp"] and no_sun["lamp_in_scene"], "a sunless scene gets the Star Lamp")
        with_sun = report["with_sun"]
        self.assertEqual(with_sun["stops"], 0.0)
        self.assertFalse(with_sun["star_lamp"] or with_sun["lamp_in_scene"], "a scene sun keeps the lamp off")
