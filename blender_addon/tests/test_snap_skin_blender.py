"""Snap poses must move weighted vertices while preserving rigid node motion."""

import os
from pathlib import Path
import subprocess
import unittest


class SnapSkinTest(unittest.TestCase):
    @unittest.skipUnless(os.environ.get("BLENDER_BIN"), "requires BLENDER_BIN")
    def test_weighted_skin_and_rigid_node(self):
        probe = Path(__file__).with_name("snap_skin_blender_probe.py")
        result = subprocess.run(
            [os.environ["BLENDER_BIN"], "-b", "--factory-startup", "--disable-autoexec",
             "--python-exit-code", "1", "--python", str(probe)],
            capture_output=True, text=True, timeout=60,
        )
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
