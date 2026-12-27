"""Glow, wear and old groups in the projected decals that share the nodes of their material (WOR-4034).

Runs ``shared_receiver_blender_probe.py``, a unittest of its own, in headless Blender (skipped when
Blender is not installed; ``BLENDER_BIN`` names the program). A snap Blender has its own ``/tmp``:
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

import blender_user_config

PROBE = Path(__file__).resolve().parent / "shared_receiver_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class SharedReceiverBlenderTests(unittest.TestCase):
    def test_the_probe_passes_in_blender(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", directory],
                capture_output=True, text=True, timeout=600, env=blender_user_config.env(Path(directory) / "config"),
            )
            result = Path(directory) / "result.json"
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
            self.assertTrue(report["good"], run.stderr[-6000:])
            self.assertEqual(report["run"], 10)


if __name__ == "__main__":
    unittest.main()
