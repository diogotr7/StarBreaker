"""The materials of the Game match lighting mode are the ones that the exporter makes (WOR-3857).

Runs ``probe_materials_blender_probe.py`` in headless Blender (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program).

The exporter makes the same nodes (``crates/starbreaker-nodes/src/probe.rs``). Both sides must give
``tests/fixtures/probe_materials.json`` of that crate. After a change to
``environment_probe_nodes.py``, ``fog_ambient_nodes.py`` or ``fog_volumes.py`` write it again with
``python3 tests/test_probe_materials_blender.py --write`` and port the change.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "probe_materials_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
MATERIALS = Path(__file__).resolve().parents[2] / "crates" / "starbreaker-nodes" / "tests" / "fixtures" / "probe_materials.json"


def probe() -> dict:
    """What the probe reports."""
    with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
        result = Path(directory) / "result.json"
        run = subprocess.run(
            [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
            capture_output=True, text=True, timeout=600,
        )
        if not result.is_file():
            raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
        return json.loads(result.read_text(encoding="utf-8"))


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ProbeMaterialsBlenderTests(unittest.TestCase):
    def test_the_materials_are_the_ones_that_the_exporter_makes(self) -> None:
        self.assertEqual(probe(), json.loads(MATERIALS.read_text(encoding="utf-8")))


if __name__ == "__main__":
    if "--write" in sys.argv:
        # One node in each line, and the links of a material in one line.
        text = json.dumps(probe()).replace(', {"name"', ',\n{"name"').replace(', "links"', ',\n"links"')
        MATERIALS.write_text(text + "\n", encoding="utf-8", newline="\n")
    else:
        unittest.main()
