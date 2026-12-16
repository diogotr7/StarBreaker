"""A rebuilt shared node group keeps the links of the nodes that use it (WOR-2168).

Runs ``group_rebuild_links_blender_probe.py`` in headless Blender (skipped when Blender
is not installed; ``BLENDER_BIN`` names the program). Clearing the interface of a stale
``SB To Principled`` (or projected decal) group removed its sockets, so every material lost its links to it
and the ship rendered black.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "group_rebuild_links_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class GroupRebuildLinksBlenderTests(unittest.TestCase):
    def test_a_stale_shared_group_keeps_its_users_links(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        self.assertEqual(set(report["cases"]), {"to_principled", "projected_decal"}, report)
        for name, case in report["cases"].items():
            with self.subTest(group=name):
                self.assertTrue(case["same_tree"] and case["rebuilt"], case)
                self.assertTrue(case["before"]["linked_inputs"] and case["before"]["output_linked"], case)
                self.assertEqual(case["after"], case["before"], f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
