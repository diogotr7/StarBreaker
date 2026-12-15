"""Emission of ``SB To Principled`` in Blender: in Game match a glow shows the camera and lights nothing.

Runs ``emission_camera_blender_probe.py`` in headless Blender (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program). WOR-1973: Cycles used every emissive mesh as a
mesh light; the engine's glow casts no light (it reaches other surfaces only through baked probes).
In the Realistic mode the glow still lights the scene.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "emission_camera_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class EmissionCameraBlenderTests(unittest.TestCase):
    def test_game_match_glow_shows_the_camera_and_lights_nothing(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=900,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        for lighting_type, row in report["rows"].items():
            with self.subTest(lighting_type=lighting_type):
                message = f"{lighting_type} {row} (Blender {report['blender']})"
                self.assertAlmostEqual(row["game_match_floor"], 0.0, delta=1e-4, msg=message)
                self.assertGreater(row["game_match_pane"], 0.9, msg=message)
                self.assertGreater(row["realistic_floor"], 0.05, msg=message)
                self.assertAlmostEqual(row["realistic_pane"], row["game_match_pane"], delta=0.05, msg=message)
        # A glow behind clear glass stays in view: the refracted camera ray still sees it.
        self.assertGreater(report["through_glass"], 0.9, msg=f"through glass {report['through_glass']}")


if __name__ == "__main__":
    unittest.main()
