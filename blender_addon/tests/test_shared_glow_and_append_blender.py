"""The shared glow slider and an appended package, in Blender (WOR-3847).

Runs ``shared_glow_and_append_blender_probe.py`` in headless Blender (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program). A snap Blender has its own ``/tmp``: set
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

import blender_user_config

PROBE = Path(__file__).resolve().parent / "shared_glow_and_append_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class SharedGlowAndAppendBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", directory],
                capture_output=True, text=True, timeout=600, env=blender_user_config.env(Path(directory) / "config"),
            )
            result = Path(directory) / "result.json"
            if not result.is_file():
                raise AssertionError(run.stdout[-3000:] + run.stderr[-3000:])
            cls.report = json.loads(result.read_text(encoding="utf-8"))

    def test_a_glow_copy_is_made_only_when_the_slider_leaves_zero(self) -> None:
        glow = self.report["glow"]
        own = 400.0 * 0.1 ** 2
        for step, strength in (("fresh", 0.0), ("up", 2.0), ("up_reopened", 2.0), ("higher", 3.0),
                               ("down", 0.0), ("down_reopened", 0.0), ("up_again", 2.0)):
            with self.subTest(step=step):
                state = glow[step]
                expected = 400.0 * (0.1 + strength) ** 2 if strength else own
                self.assertEqual([round(value, 1) for value in state["glow"]], [round(expected, 1)] * 2)
                self.assertEqual(state["sampling"], ["NONE"] * 2)
                self.assertEqual(state["copies"], [] if step == "fresh" else sorted(state["slots"]))
        self.assertEqual([name + "__shared_glow" for name in glow["fresh"]["slots"]], glow["up"]["slots"])
        self.assertEqual(glow["up_again"]["slots"], glow["up"]["slots"], "a second move makes no second copy")

    def test_an_append_leaves_no_double_of_a_shared_group(self) -> None:
        append = self.report["append"]
        shared, cull = "SB To Principled Standard", "StarBreaker Runtime Backface Cull"
        self.assertIn(f"{shared}.001", append["before"]["groups"])
        self.assertFalse(append["before"]["backface"], "the test looks for the exact name")
        self.assertEqual((append["removed"], append["again"]), (5, 0))
        # Kept: another version, a group that reads an object of its package or another texture, and a group
        # of the user. "SB One Texture" reads one texture from two export folders.
        self.assertEqual(append["appended_uses"], [
            shared, cull, "SB Outer", "SB Other Version.001", "SB Decal Box.001",
            "SB One Texture", "SB Other Texture.001", "SB_Tint_Decal_Adaptor", "User Group.001"])
        self.assertNotIn(f"{shared}.001", append["groups"])
        self.assertTrue(append["backface"])

    def test_an_append_merges_the_groups_of_one_texture_and_not_of_one_file_name(self) -> None:
        textures = self.report["textures"]
        one, two = textures["one"], textures["two"]
        for kind in ("mip", "outer", "relief"):
            for folder in ("shared", "ship_two"):  # in both files
                with self.subTest(kind=kind, folder=folder):
                    self.assertEqual(two[f"{kind} {folder}"], one[f"{kind} {folder}"])
        for name, (_group, file) in textures["before"].items():
            with self.subTest(node=name):
                self.assertEqual(two[name][1], file, "the merge changed the texture")
        self.assertNotEqual(one["stored"][0], one["mip ship_two"][0], "one file in two colour spaces")
        self.assertEqual((textures["removed"], textures["again"]), (6, 0))


if __name__ == "__main__":
    unittest.main()
