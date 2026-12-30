"""The finished materials of an outfit and of a hair style in headless Blender (WOR-3920): each test is in
``finished_items_blender_probe.py``. Runs when ``BLENDER_BIN`` names Blender (else skipped)."""

from __future__ import annotations

import os
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).with_name("finished_items_blender_probe.py")
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class FinishedItemsBlenderTests(unittest.TestCase):
    def test_the_probe_passes(self) -> None:
        with tempfile.TemporaryDirectory() as folder:
            done = subprocess.run(
                [str(BLENDER), "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", folder],
                capture_output=True, text=True, timeout=300,
            )
        self.assertEqual(done.returncode, 0, done.stdout[-3000:] + done.stderr[-6000:])
        self.assertIn("\nOK", done.stderr)


if __name__ == "__main__":
    unittest.main()
