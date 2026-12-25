"""Skin meshes of one skeleton scatter as one random-walk medium (WOR-2292).

Runs ``skin_medium_blender_probe.py`` in headless Blender (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program). Cycles random-walk subsurface scatters only
inside the object it starts in, so the open edge where a character's head meets its body
drew a dark line. The fix renders every random-walk skin mesh of a skeleton inside the
largest one; each keeps its own object, materials and visibility.

The exporter makes the same node group (``crates/starbreaker-nodes/src/skin_medium.rs``). Both
sides must give ``tests/fixtures/skin_medium.json`` of that crate. After a change to
``skin_medium.py`` write it again with ``python3 tests/test_skin_medium_blender.py --write`` and
port the change.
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

PROBE = Path(__file__).resolve().parent / "skin_medium_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
GROUP = Path(__file__).resolve().parents[2] / "crates" / "starbreaker-nodes" / "tests" / "fixtures" / "skin_medium.json"

BODY = [("torso", 0.0, 0.0), ("bra", 0.1, 0.0), ("torso", 0.2, 0.0), ("bra", 0.3, 0.0), ("torso", 0.4, 0.0), ("bra", 0.5, 0.0)]
HEAD = [("head", 0.6, 0.5), ("head", 0.7, 0.5)]
TEETH = [("teeth", 0.9, 0.0)]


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
class SkinMediumBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.report = probe()

    def faces(self, tag: str) -> list[tuple]:
        return [tuple(f) for f in self.report[tag]["body_faces"]]

    def test_the_largest_skin_mesh_renders_every_skin_mesh_of_its_skeleton(self) -> None:
        for tag in ("joined", "again"):
            with self.subTest(tag):
                self.assertEqual(self.faces(tag), sorted(BODY + HEAD + TEETH, key=lambda r: (r[1], r[2], r[0])))
                rays = self.report[tag]["rays"]
                self.assertEqual(rays, {"body": True, "head": False, "teeth": False, "garment": True})

    def test_a_refresh_keeps_one_modifier_last_on_the_host_only(self) -> None:
        for tag in ("joined", "again"):
            with self.subTest(tag):
                modifiers = self.report[tag]["modifiers"]
                self.assertEqual(modifiers["body"], ["StarBreaker Armature", "StarBreaker Skin Medium"])
                for name in ("head", "teeth", "garment"):
                    self.assertEqual(modifiers[name], ["StarBreaker Armature"])

    def test_a_hidden_part_leaves_the_medium(self) -> None:
        self.assertEqual(self.faces("head_hidden"), sorted(BODY + TEETH, key=lambda r: (r[1], r[2], r[0])))

    def test_a_hidden_host_lets_the_others_render_themselves(self) -> None:
        rays = self.report["body_hidden"]["rays"]
        self.assertTrue(rays["head"] and rays["teeth"], rays)

    def test_a_new_material_reaches_the_medium(self) -> None:
        teeth = [("head", 0.9, 0.0)]
        self.assertEqual(self.faces("rematerialled"), sorted(BODY + HEAD + teeth, key=lambda r: (r[1], r[2], r[0])))

    def test_the_group_is_the_one_that_the_exporter_makes(self) -> None:
        self.assertEqual(self.report["group"], json.loads(GROUP.read_text(encoding="utf-8")))


if __name__ == "__main__":
    if "--write" in sys.argv:
        GROUP.write_text(json.dumps(probe()["group"], indent=1) + "\n", encoding="utf-8", newline="\n")
    else:
        unittest.main()
