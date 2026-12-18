"""The add-on's Auto Exposure operator (WOR-1392), rendered in Blender.

Runs ``view_exposure_blender_probe.py`` (skipped when Blender is not installed;
``BLENDER_BIN`` names the program) on the factory scene and, when
``SB_VIEW_EXPOSURE_PROBE_BLEND`` names an imported scene and ``SB_VIEW_EXPOSURE_PROBE_CAMERAS``
lists camera files (``os.pathsep``-separated), on that scene. Rule:
``docs/game-tone-map-and-exposure.md``, "Auto-exposure".
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "view_exposure_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
#: Two renders of one scene differ by sample noise; the metered mean of log2 luminance
#: moves far less than this.
TOLERANCE_STOPS = 0.05


@unittest.skipUnless(BLENDER and Path(BLENDER).exists(), "requires Blender (set BLENDER_BIN)")
class ViewExposureBlenderTests(unittest.TestCase):
    def _run(self, *extra: str) -> dict:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE),
                 "--", str(result), *extra],
                capture_output=True, text=True, timeout=3000,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            return json.loads(result.read_text(encoding="utf-8"))

    def _check(self, report: dict) -> None:
        print(json.dumps(report, indent=2))
        self.assertTrue(report["rows"])
        for row in report["rows"]:
            with self.subTest(shot=row["shot"]):
                self.assertEqual(row["status"], ["FINISHED"])
                self.assertAlmostEqual(row["stops"], row["want_stops"], delta=TOLERANCE_STOPS)
                self.assertEqual((row["view_transform"], row["look"]), ("Standard", "None"))
                self.assertTrue(row["untouched"], "metering changed a node tree or a light")

    def test_factory_scene_exposure_comes_from_the_rule(self) -> None:
        report = self._run()
        self._check(report)
        view = report["view"]
        with self.subTest("3D view (WOR-2447)"):
            self.assertLess(view["frame_error"], 1e-5, "the temporary camera frames another view")
            self.assertLess(view["matrix_error"], 1e-5, "the temporary camera stands elsewhere")
            self.assertAlmostEqual(view["stops"], report["rows"][0]["want_stops"], delta=TOLERANCE_STOPS)
            self.assertTrue(view["camera_view_meters_scene_camera"])
            self.assertTrue(view["restored"], "metering the view left a camera or changed the scene")

    @unittest.skipUnless(os.environ.get("SB_VIEW_EXPOSURE_PROBE_BLEND"), "set SB_VIEW_EXPOSURE_PROBE_BLEND")
    def test_imported_scene_exposure_comes_from_the_rule(self) -> None:
        cameras = os.environ.get("SB_VIEW_EXPOSURE_PROBE_CAMERAS", "").split(os.pathsep)
        self._check(self._run(os.environ["SB_VIEW_EXPOSURE_PROBE_BLEND"], *filter(None, cameras)))


if __name__ == "__main__":
    unittest.main()
