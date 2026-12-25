"""The node data of the Rust material writer is what the add-on makes now (WOR-3335).

Runs ``scripts/dump_node_data.py`` in headless Blender 5.1 and compares its files with those in
``crates/starbreaker-nodes/data/``. ``BLENDER_5_1_BIN`` names the program; without it the test is
skipped, as another version gives other sockets. If a file is old, run the script again.
"""

from __future__ import annotations

import difflib
import os
import subprocess
import tempfile
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ADDON_ROOT / "scripts" / "dump_node_data.py"
DATA = ADDON_ROOT.parent / "crates" / "starbreaker-nodes" / "data"
BLENDER = os.environ.get("BLENDER_5_1_BIN")


@unittest.skipUnless(BLENDER, "requires Blender 5.1 (set BLENDER_5_1_BIN)")
class NodeDataBlenderTests(unittest.TestCase):
    def test_the_files_are_what_the_script_writes_now(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(SCRIPT), "--", directory],
                capture_output=True, text=True, timeout=300,
            )
            self.assertEqual(run.returncode, 0, run.stdout[-3000:] + run.stderr[-3000:])
            for name in ("fixed_groups.json", "node_catalogue.json", "mesh_objects.json"):
                with self.subTest(file=name):
                    stored = (DATA / name).read_text(encoding="utf-8").splitlines()
                    now = (Path(directory) / name).read_text(encoding="utf-8").splitlines()
                    changes = list(difflib.unified_diff(stored, now, "stored", "now", n=0, lineterm=""))
                    self.assertFalse(changes, f"{name} is old, run {SCRIPT.name} again:\n" + "\n".join(changes[:20]))


if __name__ == "__main__":
    unittest.main()
