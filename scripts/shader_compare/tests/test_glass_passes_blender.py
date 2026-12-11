"""Glass in the edge passes (WOR-1605), in headless Blender.

On an interior shot through a canopy the glass mesh edges became ship edge
points where the game frame shows the hangar through the glass, and the solve
drifted (Hyun 6: 0.9 m off the centre line, 16 degrees of roll). The passes
must see through a GlassPBR material: a pane in front of the camera, or the
glass faces of a mixed object, add no coverage and no edge points.

Runs ``glass_passes_blender_probe.py`` when Blender is found (``BLENDER_BIN``,
``blender`` on PATH, or ``/snap/bin/blender``); skips otherwise.
"""
import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender") or (
    "/snap/bin/blender" if Path("/snap/bin/blender").exists() else None)


@unittest.skipUnless(BLENDER, "requires Blender")
class GlassPasses(unittest.TestCase):
    def test_glass_adds_no_edge_points(self):
        # A snap Blender has its own /tmp: keep the result under the home folder.
        base = os.environ.get("PAPERCLIP_RUN_SCRATCH_DIR") or str(Path.home())
        with tempfile.TemporaryDirectory(dir=base) as tmp:
            result = Path(tmp) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1",
                 "--python", str(HERE / "glass_passes_blender_probe.py"), "--", str(result)],
                capture_output=True, text=True, timeout=600)
            self.assertEqual(run.returncode, 0, run.stdout[-3000:] + run.stderr[-3000:])
            r = json.loads(result.read_text())
        self.assertGreater(r["truth_coverage_pixels"], 500, r)
        self.assertEqual(r["coverage_pixels_differ"], 0, r)
        self.assertLess(r["max_position_diff_m"], 1e-3, r)
        self.assertEqual(r["edge_points_with_glass"], r["edge_points_truth"], r)


if __name__ == "__main__":
    unittest.main()
