"""A character of an old export is exported again by the add-on, in headless Blender (WOR-4574).

Runs `character_export_again_blender_probe.py` when Blender is installed (`BLENDER_BIN` names it, else skipped). A snap
Blender has its own `/tmp`: set `TMPDIR` to a folder under your home.
"""

from __future__ import annotations

import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

import blender_user_config

PROBE = Path(__file__).with_name("character_export_again_blender_probe.py")
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
OLD = "This file is from an old export. Export {} again to fix the materials."

# Fake `character build`: it puts the new files, if there are any, over the package. `serve` ends at once.
FAKE = textwrap.dedent(
    """
    import json, os, shutil, sys
    from pathlib import Path
    if sys.argv[2] == "serve":
        sys.exit(1)
    options = [a for a in sys.argv[3:] if a.startswith("--") and a not in ("--", "--json")]
    args = dict(a[2:].split("=", 1) for a in options if "=" in a)
    root = Path(sys.argv[-1])
    with open(root.parent / "calls.jsonl", "a") as log:
        log.write(json.dumps(options) + "\\n")
    with open(root.parent / "roots.txt", "a") as log:
        log.write(str(root) + "\\n")
    package = args["package"].replace("_", " ") + "_LOD0_TEX" + args["texture-mip"]
    written = []
    for file in sorted((root.parent / "new" / package).glob("scene.*")):
        target = root / "Packages" / package / file.name
        shutil.copy(file, str(target) + ".tmp")
        os.replace(str(target) + ".tmp", target)  # as the exporter does
        written.append(f"Packages/{package}/{file.name}")
    print(json.dumps({"schema": "starbreaker.character_build", "version": 5, "ok": True, "export_root": str(root),
                      "package": args["package"], "scene": f"Packages/{package}/scene.json", "created": bool(written),
                      "build": {}, "files": {"written": written, "kept": []}, "errors": []}))
    """
)


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ExportAgainBlenderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            folder = cls.folder = Path(directory).resolve()
            fake = folder / "starbreaker"
            fake.write_text(f"#!{sys.executable}\n{FAKE}")
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(fake), str(folder)],
                capture_output=True, text=True, timeout=300, env=blender_user_config.env(folder / "config"),
            )
        line = next((r for r in run.stdout.splitlines() if r.startswith("RESULT ")), None)
        if line is None:
            raise AssertionError(run.stdout[-4000:] + run.stderr[-4000:])
        cls.result = json.loads(line[len("RESULT "):])

    def test_the_open_file_of_an_old_package_gets_the_new_character_with_no_message(self) -> None:
        found = self.result["open"]
        self.assertEqual(found["shown"], [])
        self.assertEqual(found["waiting"], [True])
        self.assertEqual(found["packages"], {"syn hero_LOD0_TEX2": [False, 4]})
        self.assertIn("It is exported again.", found["status"])
        self.assertTrue(found["builder"], "the Character Builder has the new character")
        # One call, with the outfit of the character: pieces to wear, and an item on a port.
        self.assertEqual(found["calls"], [[
            "--package=syn_hero", "--gender=female", "--texture-mip=2", "--wear=syn_suit", "--wear=syn_helmet",
            "--attach=syn_suit/back=syn_gun", "--outfit"]])

    def test_the_work_of_the_user_stays(self) -> None:
        found = self.result["open"]
        self.assertEqual((found["place"], found["pose"]), ([3, 4, 0], [0, 0, 0.5]))
        self.assertEqual(found["bone_constraints"], ["My limit"])
        self.assertEqual(found["camera"], [True, "Arm", True, True])
        self.assertTrue(found["backup"], "the old file, with what the user saved in it")
        self.assertEqual(found["files"], [
            "liveries.json", "palettes.json", "scene.before_export.blend", "scene.blend", "scene.blend1", "scene.json"])
        self.assertEqual(self.result["undo"], {"syn hero_LOD0_TEX2": [True, 3]})

    def test_a_second_export_never_writes_over_the_file_with_the_work_of_the_user(self) -> None:
        self.assertEqual(self.result["twin"], {
            "calls": 2, "old": [False, False], "kept": True, "files": ["scene.before_export.blend"]})
        self.assertEqual(self.result["shared"], {
            "kept": [True, True], "both": [True, True], "calls": 3,
            "files": ["scene.before_export.2.blend", "scene.before_export.blend"]})

    def test_all_that_the_user_hung_on_the_character_follows_the_new_one(self) -> None:
        found = self.result["rigged"]
        self.assertFalse(found["old"])
        self.assertEqual(found["not_on_the_new_armature"], [])
        self.assertEqual(found["not_on_the_new_body"], [])
        self.assertEqual(found["hook"], ["Arm", 5])
        self.assertEqual((found["gun_bone"], found["barrel"]), ("Arm", True), "another package on the hand")
        self.assertEqual(found["rider"], [True, True, 2], "a second character on this one")
        self.assertEqual(found["ik"], [True, True, 0.25])
        self.assertEqual(found["drivers"], ['pose.bones["Arm"].scale'])
        # Only the old character went.
        self.assertEqual(found["gone"], ["StarBreaker rigged_LOD0_TEX2", "rigged_armature", "rigged_body"])

    def test_the_message_names_what_does_not_stay(self) -> None:
        found = self.result["rigged"]
        lost = ("These did not stay: the NLA track My walk of rigged_armature, the material My gold of rigged_body, "
                "the modifier My solidify of rigged_body, the link from My info to a part of the character.")
        self.assertIn(lost, found["status"])
        self.assertEqual(found["shown"], [
            "rigged_LOD0_TEX2 is exported again.", lost, "Undo brings the old character back."])

    def test_the_window_can_show_another_scene(self) -> None:
        for name, others in (("away_LOD0_TEX2", [[], None]), ("both_LOD0_TEX2", None)):
            with self.subTest(name):
                found, new = self.result[name], f"StarBreaker {name}.001"  # the old one had the name
                here = [[new], new]
                self.assertEqual((found["shown"], found["window"], found["packages"]), ([], "Other", {name: [False, 4]}))
                self.assertEqual(found["scenes"], {"Scene": here, "Other": others or here})

    def test_a_character_that_the_user_deleted_is_replaced_in_the_scene(self) -> None:
        self.assertEqual(self.result["deleted"], [True, False])

    def test_two_characters_and_a_ship(self) -> None:
        found = self.result["mixed"]
        # One after the other, from the build record of each. The ship has none: the message stays.
        self.assertEqual([call[0] for call in found["calls"]], ["--package=friend", "--package=stale_program"])
        self.assertEqual(found["calls"][0][1:], [
            f"--chf={self.folder}/Me.chf", "--texture-mip=2", "--choices=selected", "--style=hair_01", "--outfit"])
        # A program that writes the old materials again: the character stays, and there is no second try.
        self.assertEqual(found["packages"], {
            "friend_LOD0_TEX2": [False, 4], "stale program_LOD0_TEX2": [True, 3], "ship_LOD0_TEX2": [True, 3]})
        self.assertEqual(len(found["shown"]), 2, found["shown"])
        self.assertEqual(found["shown"][0], OLD.format("ship_LOD0_TEX2"))
        self.assertIn("Update the program", found["shown"][1])

    def test_cancel_also_stops_the_character_that_waits(self) -> None:
        self.assertEqual(self.result["cancel"], {
            "waiting": 2, "shown": [], "packages": {"first_LOD0_TEX2": [True, 3], "second_LOD0_TEX2": [True, 3]}})

    def test_a_bad_value_in_the_scene_file_starts_nothing(self) -> None:
        for name, (shown, calls, copies) in self.result["bad_values"].items():
            with self.subTest(name):
                self.assertEqual(len(shown), 1, shown)
                self.assertTrue(shown[0].startswith(OLD.format(f"bad {name}_LOD0_TEX2")), shown)
                self.assertEqual((calls, copies), ([], []))
        self.assertIn("is not a file on this computer", self.result["bad_values"]["network"][0][0])

    def test_the_export_goes_only_to_the_folder_above_packages(self) -> None:
        found = self.result["places"]
        for name in ("relative", "dots"):
            self.assertEqual((found[name]["waiting"], found[name]["calls"], found[name]["shown"]), (0, 0, 1), name)
            self.assertIn("not in the Packages folder", found[name]["refused"])
        self.assertEqual((found["dots_in_an_export"]["waiting"], found["dots_in_an_export"]["calls"]), (1, 1))
        self.assertEqual(found["dots_in_an_export"]["root"], str(self.folder / "export"))

    def test_a_relative_program_path_is_refused(self) -> None:
        found = self.result["relative_program"]
        self.assertEqual((found["waiting"], found["calls"]), (0, 0))
        self.assertIn("is not a full path", found["shown"][0])

    def test_no_program_gives_the_message_with_the_cause(self) -> None:
        found = self.result["no_program"]
        self.assertEqual(found["waiting"], 0)
        self.assertEqual(found["packages"]["stale program_LOD0_TEX2"], [True, 3])
        self.assertTrue(found["shown"][0].startswith(OLD.format("stale program_LOD0_TEX2")), found["shown"])
        self.assertIn("The StarBreaker program was not found", found["shown"][0])


if __name__ == "__main__":
    unittest.main()
