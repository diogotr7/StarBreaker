"""The host's corner values move onto a relief POM decal face (WOR-1388).

Runs ``relief_pom_host_mesh_blender_probe.py`` in headless Blender (skipped when Blender is
not installed; ``BLENDER_BIN`` names the program). After the move each decal corner holds
the host's UVs and colour at its position, and the decal's own values sit in the
``starbreaker_decal_*`` layers. A second run changes nothing.
A snap Blender has its own ``/tmp``: set ``TMPDIR`` to a folder under your home.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "relief_pom_host_mesh_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReliefPomHostMeshBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            if not result.is_file():
                raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
            cls.report = json.loads(result.read_text(encoding="utf-8"))

    def assertClose(self, got, want, msg=""):
        self.assertEqual(len(got), len(want), msg)
        for g, w in zip(got, want):
            self.assertAlmostEqual(g, w, delta=1e-4, msg=f"{msg}: {got} != {want}")

    def test_each_decal_face_names_its_host_face(self) -> None:
        self.assertEqual(self.report["first"], {"1": 0})
        self.assertEqual(self.report["second"], {"1": 0})

    def test_decal_corners_take_the_host_values_at_their_position(self) -> None:
        for corner, values in self.report["first_corners"].items():
            self.assertClose(values["uv"], values["want_uv"], f"UVMap {corner}")
            self.assertClose(values["uv2"], values["want_uv2"], f"UVMap.001 {corner}")
            self.assertClose(values["color"], values["want_color"], f"Color {corner}")

    def test_the_decal_keeps_its_own_values_in_its_layers(self) -> None:
        for corner, values in self.report["first_corners"].items():
            own = values["own"]
            self.assertClose(values["decal_uv"], own["uv"], f"decal uv {corner}")
            self.assertClose(values["decal_uv2"], own["uv2"], f"decal uv2 {corner}")
            self.assertClose(values["decal_color"], own["color"], f"decal colour {corner}")

    def test_a_second_run_changes_nothing(self) -> None:
        self.assertEqual(self.report["first_corners"], self.report["second_corners"])

    def test_restore_puts_the_decal_values_back(self) -> None:
        self.assertEqual(self.report["restored"], 1)
        for corner, values in self.report["restored_corners"].items():
            own = values["own"]
            self.assertClose(values["uv"], own["uv"], f"UVMap {corner}")
            self.assertClose(values["uv2"], own["uv2"], f"UVMap.001 {corner}")
            self.assertClose(values["color"], own["color"], f"Color {corner}")

    def test_host_corners_are_untouched(self) -> None:
        for got, x, y in zip(self.report["host_uv"], (0, 4, 4, 0), (0, 0, 4, 4)):
            self.assertClose(got, (0.1 * x + 0.2, 0.05 * y + 0.3), "host UVMap")


if __name__ == "__main__":
    unittest.main()
