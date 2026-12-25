"""A relief POM decal face across another object's host border is cut there (WOR-2594).

Runs ``relief_pom_host_foreign_cut_blender_probe.py`` in headless Blender (skipped when
Blender is not installed; ``BLENDER_BIN`` names the program). On the Aurora Mk2 a decal face
lies half over the lens frame (another object) and half over the wing; it kept the wing paint
over its whole area, a jagged blue step on the frame. The game blends the decal over the
surface under each pixel, so the face is cut along the frame's border and each part binds to
the host under it. A snap Blender has its own ``/tmp``: set ``TMPDIR`` to a folder under your
home.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "relief_pom_host_foreign_cut_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


def run_probe(*mode: str) -> dict:
    with tempfile.TemporaryDirectory() as directory:
        result = Path(directory) / "result.json"
        run = subprocess.run(
            [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result), *mode],
            capture_output=True, text=True, timeout=600,
        )
        if not result.is_file():
            raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
        return json.loads(result.read_text(encoding="utf-8"))


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReliefPomHostForeignCutBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.report = run_probe()

    def assertClose(self, got, want, msg="", delta=1e-4):
        self.assertEqual(len(got), len(want), msg)
        for g, w in zip(got, want):
            self.assertAlmostEqual(g, w, delta=delta, msg=f"{msg}: {got} != {want}")

    def test_the_face_is_cut_once_at_the_frame_border_not_at_the_seam(self) -> None:
        faces = self.report["faces"]
        self.assertEqual(len(faces), 2)
        xs = [sorted({round(c["co"][0], 5) for c in face["corners"]}) for face in faces]
        self.assertEqual(xs, [[0.5, 2.0], [2.0, 3.5]])

    def test_each_part_takes_the_host_under_it(self) -> None:
        over_frame, over_wing = self.report["faces"]
        self.assertEqual(self.report["pass"], 1)
        self.assertEqual(over_frame["material"], "relief_decal__host_relief_matte_grey")
        self.assertEqual(over_wing["material"], "relief_decal__host_relief_paint_blue")
        for corner in over_frame["corners"]:
            self.assertClose(corner["host_uv"], corner["want_frame_uv"], "frame host uv")
        for corner in over_wing["corners"]:
            self.assertClose(corner["host_uv"], [0.9, 0.1], "wing host uv")

    def test_the_cut_corners_keep_the_decals_own_mapping(self) -> None:
        for face in self.report["faces"]:
            for corner in face["corners"]:
                self.assertClose(corner["uv"], corner["want_uv"], "own uv")
                self.assertClose(corner["normal"], corner["want_normal"], "authored normal", delta=1e-3)

    def test_a_second_pass_cuts_nothing(self) -> None:
        self.assertEqual(self.report["second_polygons"], self.report["polygons"])
        self.assertEqual(self.report["second_faces"], self.report["faces"])


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReliefPomHostForeignTwoHostsBlenderTests(unittest.TestCase):
    """One other object with two host materials under one decal face (WOR-2637): the face
    is cut at the border between them, though every sample point meets that one object."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.report = run_probe("two_hosts")

    def test_the_face_is_cut_at_the_host_material_border(self) -> None:
        xs = [sorted({round(c["co"][0], 5) for c in face["corners"]}) for face in self.report["faces"]]
        self.assertEqual(xs, [[0.5, 2.0], [2.0, 3.5]])

    def test_each_part_takes_the_host_material_under_it(self) -> None:
        self.assertEqual(self.report["pass"], 2)
        self.assertEqual([face["material"] for face in self.report["faces"]],
                         ["relief_decal__host_relief_matte_grey", "relief_decal__host_relief_matte_dark"])

    def test_a_second_pass_cuts_nothing(self) -> None:
        self.assertEqual(self.report["second_polygons"], self.report["polygons"])
        self.assertEqual(self.report["second_faces"], self.report["faces"])


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReliefPomHostForeignDivingBorderBlenderTests(unittest.TestCase):
    """A host border with a vertex just inside the decal face that then curves far under it
    (WOR-2650, the Aurora Mk2 inner door): the run crosses the face within its gap, so the
    face is cut, though the next chain point beyond the face is far outside that gap."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.report = run_probe("dive")

    def test_the_face_is_cut_at_the_host_material_border(self) -> None:
        xs = [sorted({round(c["co"][0], 5) for c in face["corners"]}) for face in self.report["faces"]]
        self.assertEqual(xs, [[0.5, 2.0], [2.0, 3.5]])

    def test_each_part_takes_the_host_material_under_it(self) -> None:
        self.assertEqual([face["material"] for face in self.report["faces"]],
                         ["relief_decal__host_relief_matte_grey", "relief_decal__host_relief_matte_dark"])

    def test_a_second_pass_cuts_nothing(self) -> None:
        self.assertEqual(self.report["second_polygons"], self.report["polygons"])
        self.assertEqual(self.report["second_faces"], self.report["faces"])


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ReliefPomHostForeignStripEndBlenderTests(unittest.TestCase):
    """A strip that ends just past the shared edge of two decal triangles (WOR-3760, the hinge
    strips of the MTC and MDC doors): the lower triangle was left whole, and the corners it got
    from the cut of the upper one moved its centre onto the strip, so all of it took that paint."""

    @classmethod
    def setUpClass(cls) -> None:
        cls.report = run_probe("strip_end")

    def test_the_strip_paint_covers_the_strip_and_no_more(self) -> None:
        area: dict[str, float] = {}
        for face in self.report["faces"]:
            area[face["material"]] = area.get(face["material"], 0.0) + face["area"]
        self.assertEqual(set(area), {"relief_decal__host_relief_matte_grey", "relief_decal__host_relief_matte_dark"})
        self.assertAlmostEqual(area["relief_decal__host_relief_matte_grey"], 0.8 * 0.9, delta=1e-4)
        self.assertAlmostEqual(area["relief_decal__host_relief_matte_dark"], 3.0 - 0.8 * 0.9, delta=1e-4)

    def test_a_second_pass_cuts_nothing(self) -> None:
        self.assertEqual(self.report["second_polygons"], self.report["polygons"])
        self.assertEqual(self.report["second_faces"], self.report["faces"])


if __name__ == "__main__":
    unittest.main()
