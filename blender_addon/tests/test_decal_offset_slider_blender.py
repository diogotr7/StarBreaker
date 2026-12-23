"""A decal offset slider starts at the exported lift and moves only its own group (WOR-3447).

Runs ``decal_offset_slider_blender_probe.py`` in headless Blender (skipped when Blender is
not installed; ``BLENDER_BIN`` names the program): the sliders are RNA properties with a
getter and a setter, which the bpy stubs cannot prove.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "decal_offset_slider_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class DecalOffsetSliderBlenderTests(unittest.TestCase):
    def assert_state(self, state: dict, sliders: list[float], **strength: float) -> None:
        for actual, expected in zip(state["sliders"], sliders, strict=True):
            self.assertAlmostEqual(actual, expected, places=6, msg=str(state))
        for name, expected in strength.items():
            self.assertAlmostEqual(state["strength"][name], expected, places=6, msg=f"{name}: {state}")

    def test_each_slider_moves_only_its_own_group(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        # Reading a slider writes nothing: the limited copy keeps its 0.3 mm.
        self.assert_state(report["start"], [0.001, 0.001], hull=0.001, cooler=0.001, copy=0.0003, brush=0.001)
        self.assert_state(report["interior_moved"], [0.001, 0.002], hull=0.001, cooler=0.002, copy=0.002, brush=0.002)
        moved = {"hull": 0.003, "cooler": 0.002, "copy": 0.002, "brush": 0.002}
        self.assert_state(report["exterior_moved"], [0.003, 0.002], **moved)
        self.assert_state(report["reloaded"], [0.003, 0.002], **moved)


if __name__ == "__main__":
    unittest.main()
