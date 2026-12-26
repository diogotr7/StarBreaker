"""The warning for a file of an old export, in Blender (WOR-3922).

Runs ``old_export_blender_probe.py`` in headless Blender (skipped when Blender is not installed;
``BLENDER_BIN`` names the program). A snap Blender has its own ``/tmp``: set ``TMPDIR`` to a folder
under your home.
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

PROBE = Path(__file__).resolve().parent / "old_export_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
PAINT = {"apply_paint", "apply_palette", "apply_livery", "refresh_materials"}
ITEMS = {"character_pick", "character_clear", "character_set", "character_fill_magazines",
         "character_choice", "character_choice_clear"}
NEEDS_CHARACTER = {"character_set", "character_fill_magazines"}


def text(name: str) -> str:
    return f"This file is from an old export. Export {name} again to fix the materials."


def on(buttons: dict[str, bool]) -> set[str]:
    return {name for name, enabled in buttons.items() if enabled}


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class OldExportBlenderTests(unittest.TestCase):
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
            cls.result = json.loads(result.read_text(encoding="utf-8"))

    def test_an_old_file_warns_and_keeps_its_materials(self) -> None:
        for name, package in (("old_ship", "Ship"), ("old_room", "Room"), ("old_character", "Person")):
            with self.subTest(name):
                found = self.result[name]
                self.assertEqual(found["printed"], [f"StarBreaker: {text(package)}"])
                self.assertEqual(found["box"], text(package))
                self.assertEqual((found["loads"], found["changed"]), ([], False))
                self.assertEqual(on(found["buttons"][package]) & PAINT, set())
        self.assertEqual(on(self.result["old_character"]["buttons"]["Person"]), set())

    def test_a_new_file_says_nothing_and_its_buttons_work(self) -> None:
        for name in ("new_ship", "new_ship_saved", "new_character"):
            with self.subTest(name):
                found = self.result[name]
                self.assertEqual((found["printed"], found["box"]), ([], ""))
                self.assertEqual(len(found["loads"]), 1, "its empty slot is loaded")
        self.assertEqual(on(self.result["new_ship"]["buttons"]["Ship"]), PAINT | ITEMS - NEEDS_CHARACTER)
        self.assertEqual(on(self.result["new_character"]["buttons"]["Person"]), PAINT | ITEMS)

    def test_a_step_that_is_not_finished_is_a_fault_of_the_exporter(self) -> None:
        found = self.result["not_finished"]
        (line,) = found["printed"]
        self.assertIn("(world)", line)
        self.assertIn("fault of the exporter", line)
        self.assertEqual(found["box"], "")
        self.assertTrue(PAINT <= on(found["buttons"]["Ship"]))

    def test_two_packages_of_which_one_is_old(self) -> None:
        found = self.result["two"]
        self.assertEqual(found["printed"], [f"StarBreaker: {text('Old')}"])
        self.assertEqual((found["box"], found["loads"], found["changed"]), (text("Old"), ["New"], False))
        self.assertTrue(PAINT <= on(found["buttons"]["New"]))
        self.assertEqual(on(found["buttons"]["Old"]) & PAINT, set())

    def test_an_append_and_the_character_builder_warn_too(self) -> None:
        self.assertEqual(self.result["append_old_ship"], {"printed": [f"StarBreaker: {text('Ship')}"], "box": text("Ship")})
        self.assertEqual(self.result["append_new_ship"], {"printed": [], "box": ""})
        self.assertEqual(self.result["import_old_character"], {"printed": [f"StarBreaker: {text('Person')}"], "refreshed": []})
        self.assertEqual(self.result["import_new_character"], {"printed": [], "refreshed": ["Person"]})


if __name__ == "__main__":
    unittest.main()
