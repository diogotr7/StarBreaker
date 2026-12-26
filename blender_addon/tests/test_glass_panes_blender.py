"""Two glass panes that lie in the same place are drawn from both sides (WOR-3667).

Runs ``glass_panes_blender_probe.py`` in headless Blender (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program).

The exporter makes the same node groups (``crates/starbreaker-nodes/src/face_modifiers.rs``), also those of
``nodraw_faces.py``. Both sides must give ``tests/fixtures/face_modifiers.json`` of that crate. After a change
write it again with ``python3 tests/test_glass_panes_blender.py --write`` and port the change.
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

PROBE = Path(__file__).resolve().parent / "glass_panes_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
MODIFIER = "StarBreaker Glass Panes"
GROUPS = Path(__file__).resolve().parents[2] / "crates" / "starbreaker-nodes" / "tests" / "fixtures" / "face_modifiers.json"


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
class GlassPanesBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.report = probe()

    def test_the_camera_sees_the_outer_pane(self) -> None:
        self.assertLess(self.report["joined"]["outer_pane_share"], 0.9)  # the fault: holes in the glass
        self.assertEqual(self.report["apart"]["outer_pane_share"], 1.0)

    def test_each_pane_moves_along_its_normal_and_the_frame_follows_at_the_shared_edge(self) -> None:
        self.assertEqual(self.report["apart"]["height"], {"outer": [5.0, 5.0, 5.0, 5.0, 0.0, 0.0], "inner": [-5.0] * 4})
        self.assertEqual(self.report["apart"]["source_height"], [0.0] * 6)

    def test_only_culled_glass_gets_one_modifier(self) -> None:
        self.assertEqual(self.report["apart"]["modifiers"], {"outer": [MODIFIER], "inner": [MODIFIER], "opaque": []})
        self.assertEqual(self.report["two_sided"]["modifiers"]["outer"], [])

    def test_the_nodraw_modifier_stays_first(self) -> None:
        state = self.report["with_nodraw"]
        self.assertEqual(state["modifiers"]["outer"], ["StarBreaker NoDraw Faces", MODIFIER])
        self.assertEqual(state["height"]["outer"], [5.0] * 4)

    def test_the_groups_are_the_ones_that_the_exporter_makes(self) -> None:
        self.assertEqual(self.report["groups"], json.loads(GROUPS.read_text(encoding="utf-8")))


if __name__ == "__main__":
    if "--write" in sys.argv:
        GROUPS.write_text(json.dumps(probe()["groups"], indent=1) + "\n", encoding="utf-8", newline="\n")
    else:
        unittest.main()
