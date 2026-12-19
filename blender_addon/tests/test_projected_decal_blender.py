"""Authored projected decals in Blender: the composed receiver values match the reference.

Runs ``projected_decal_blender_probe.py`` in headless Blender (skipped when Blender
is not installed; ``BLENDER_BIN`` names the program). The probe draws synthetic
projectors on decal meshes cut from a curved receiver (WOR-1630), renders the values
that go into ``SB To Principled`` of the top decal layer and compares them with
``projected_decal_utils.compose``; it also checks the projector frames, refusals,
notes and that repeated runs leak nothing. A snap Blender has its own ``/tmp``: set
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

PROBE = Path(__file__).resolve().parent / "projected_decal_blender_probe.py"
LIMIT_PROBE = Path(__file__).resolve().parent / "projected_decal_limit_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ProjectedDecalBlenderTests(unittest.TestCase):
    def test_composition_matches_the_reference(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=900,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        failed = [f"{check['name']}: {check['detail']}" for check in report["checks"] if not check["ok"]]
        self.assertEqual(failed, [], f"Blender {report['blender']}")
        self.assertEqual(len(report["rows"]), 20)
        wrong = [
            f"{row['case']} / {row['output']}: got {row['got']}, want {row['want']}"
            for row in report["rows"]
            if any(abs(got - want) > row["tolerance"] for got, want in zip(row["got"], row["want"]))
        ]
        self.assertEqual(wrong, [], f"Blender {report['blender']}")

    def test_many_projectors_stay_within_the_shader_stack(self) -> None:
        """WOR-1623: a long chain on one material overflowed the Cycles SVM stack and rendered black.
        WOR-1630: each projector draws on its own decal mesh; every one of them draws."""
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(LIMIT_PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=900,
            )
            output = run.stdout + run.stderr
            self.assertTrue(result.is_file(), output[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        self.assertNotIn("out of SVM stack space", output)
        failed = [f"{check['name']}: {check['detail']}" for check in report["checks"] if not check["ok"]]
        self.assertEqual(failed, [], f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
