"""Baked environment probe fill in Blender: the render matches ``albedo · DiffuseCube(n) · intensity``.

Runs ``environment_probe_blender_probe.py`` in headless Blender (skipped when Blender is
not installed; ``BLENDER_BIN`` names the program). A snap Blender has its own ``/tmp``:
set ``TMPDIR`` to a folder under your home.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "environment_probe_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class EnvironmentProbeBlenderTests(unittest.TestCase):
    def test_fill_matches_the_engine_term(self) -> None:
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
        self.assertEqual(len(report["rows"]), 13)
        wrong = [
            f"{row['case']}: got {row['got']}, want {row['want']}"
            for row in report["rows"]
            if any(abs(got - want) > row["tolerance"] * want for got, want in zip(row["got"], row["want"]))
        ]
        self.assertEqual(wrong, [], f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
