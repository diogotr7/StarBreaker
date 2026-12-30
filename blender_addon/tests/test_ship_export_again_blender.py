"""A ship of an old export is exported again by the add-on, in headless Blender (WOR-4575).

Runs `ship_export_again_blender_probe.py` when Blender is installed (`BLENDER_BIN` names it, else skipped). A snap Blender has
its own `/tmp`: set `TMPDIR` to a folder under your home.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path

import blender_user_config

PROBE = Path(__file__).with_name("ship_export_again_blender_probe.py")
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")

# Fake `entity export-again`: it puts the new files over the package, as the exporter does.
FAKE = textwrap.dedent(
    """
    import json, os, shutil, sys
    from pathlib import Path
    assert sys.argv[1:3] == ["entity", "export-again"], sys.argv
    at = sys.argv.index("--")
    root, scene = Path(sys.argv[at + 1]), sys.argv[at + 2]
    written = []
    if (root.parent / "new" / Path(scene).parent.name / "crash").exists():
        sys.exit("a fault")
    for file in sorted((root.parent / "new" / Path(scene).parent.name).glob("scene.*")):
        target = (root / scene).with_name(file.name)
        if file.suffix != ".blend1" and target.read_bytes() != file.read_bytes():
            shutil.copy(file, str(target) + ".tmp")
            os.replace(str(target) + ".tmp", target)
            written.append(target.relative_to(root).as_posix())
    print(json.dumps({"schema": "starbreaker.entity_export_again", "version": 1, "ok": True, "export_root": str(root),
                      "scene": scene, "files": {"written": written}, "errors": []}))
    """
)

#: What `look` finds when all work of the user is on the new ship.
KEPT = {
    "old": [False], "root": ["My ship"], "vertices": [4, 4], "place": [1, 2, 3], "camera": [True, True, True], "mirror": True,
    "constraints": ["Copy Transforms", "My limit"], "follows": True, "copy": [3, True], "crate": [6, True], "animated": True,
    "notes": "notes", "scenes": ["My scene"], "resolution": 1234, "world": "My world", "worlds": 1,
    "collections": "of the package",
    "hidden": {"My cube": [False, False, True], "clone": [True, True, False], "door": [False, False, True],
               "hull": [True, True, False]},
    "objects": ["My camera", "My cube", "My ship", "clone", "crate", "door", "door.001", "hull", "new_hatch", "rig"],
}
OLD = {**KEPT, "old": [True], "vertices": [3, 3],
       "hidden": {name: value for name, value in KEPT["hidden"].items() if name != "clone"},
       "objects": sorted({*KEPT["objects"], "hatch"} - {"new_hatch"})}


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ShipExportAgainBlenderTests(unittest.TestCase):
    maxDiff = None

    @classmethod
    def setUpClass(cls) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            folder = Path(directory).resolve()
            fake = folder / "starbreaker"
            fake.write_text(f"#!{sys.executable}\n{FAKE}")
            fake.chmod(0o755)
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(fake), str(folder)],
                capture_output=True, text=True, timeout=300, env=blender_user_config.env(folder / "config"),
            )
        line = next((r for r in run.stdout.splitlines() if r.startswith("RESULT ")), None)
        if line is None:
            raise AssertionError(run.stdout[-4000:] + run.stderr[-4000:])
        cls.result = json.loads(line[len("RESULT "):])

    def look(self, name: str, key: str = "look") -> dict:
        """What the probe saw; the text `of the package` when only the ship and the user have a collection."""
        found = self.result[name][key]
        # An append gives the one of the ship a number: the old one is still there then.
        right = found["collections"] in [["Collection", f"StarBreaker {name}{number}"] for number in ("", ".001")]
        return {**found, "collections": "of the package" if right else found["collections"]}

    def test_the_open_file_of_an_old_ship_gets_the_new_one_with_the_work_of_the_user(self) -> None:
        found = self.result["own"]
        self.assertEqual(found["shown"], [])
        self.assertIn("The old one is in scene.before_export.blend.", found["status"])
        self.assertTrue(found["file"], "the open file is still the one of the ship")
        self.assertEqual(self.look("own"), KEPT)
        self.assertEqual(self.look("own", "saved"), KEPT, "after a save and an open")
        self.assertEqual(found["carried_marks"], [])

    def test_the_old_ship_stays_in_a_copy_with_the_work_that_was_not_saved(self) -> None:
        self.assertEqual(self.look("own", "backup"), OLD)
        self.assertEqual(self.result["own"]["files"], ["scene.before_export.blend", "scene.blend"], "no other file stays")

    def test_an_old_program_leaves_the_file_with_the_work_of_the_user_open(self) -> None:
        found = self.result["stale"]
        self.assertEqual(len(found["shown"]), 1, found["shown"])
        self.assertIn("Update the program", found["shown"][0])
        self.assertIn("is open now as scene.before_export.blend", found["shown"][0])
        self.assertEqual((found["file"], self.look("stale")), ("scene.before_export.blend", OLD))
        self.assertEqual(found["files"], ["scene.before_export.blend", "scene.blend"])

    def test_a_fault_in_the_last_step_opens_the_file_with_the_work_of_the_user(self) -> None:
        found = self.result["fault"]
        self.assertIn("is open now as scene.before_export.blend", found["shown"][0])
        self.assertEqual((found["file"], self.look("fault")), ("scene.before_export.blend", OLD))

    def test_a_script_that_blender_blocked_does_not_run_in_the_new_file(self) -> None:
        self.assertEqual(self.result["script"], {"blocked": True, "old": [False], "drivers": 1, "scale": 0.0},
                         "a driver that Blender blocks gives 0, one that runs gives 2")

    def test_a_ship_in_another_file(self) -> None:
        found = self.result["short"]
        self.assertEqual((found["shown"], self.look("short")), ([], KEPT))
        self.assertIn("Undo brings the old one back.", found["status"])

    def test_the_window_can_show_a_scene_with_no_ship(self) -> None:
        for name in ("away_own", "away_append"):
            with self.subTest(name):
                found, ship = self.result[name], f"StarBreaker {name}"
                self.assertEqual((found["shown"], found["window"]), ([], ["Other", "Mine"]))
                self.assertEqual(found["ships"], {"Scene": {ship: [False, False]}, "Other": {}})
        self.assertEqual(self.result["away_append"]["undo"], {"Scene": {ship: [True, False]}, "Other": {}})

    def test_a_ship_in_two_scenes_stays_in_both(self) -> None:
        def ships(old: bool) -> dict:
            return {"Scene": {ship: [old, False]}, "Other": {ship: [old, False, True]}}  # the eye is off in one view layer

        for name in ("both_own", "both_append"):
            with self.subTest(name):
                found, ship = self.result[name], f"StarBreaker {name}"
                self.assertEqual((found["shown"], found["window"]), ([], ["Other", "Mine"]))
                self.assertEqual(found["ships"], ships(False))
                self.assertEqual(found["fleet"], [ship], "in the collection of the user that had the old ship")
        self.assertEqual(self.result["both_append"]["undo"], ships(True))

    def test_a_long_append_waits_for_the_button(self) -> None:
        found = self.result["long"]
        self.assertEqual(len(found["shown"]), 1, found["shown"])
        self.assertIn("Press Export Again in the StarBreaker panel", found["shown"][0])
        self.assertIn("about 1 minute.", found["shown"][0])
        self.assertEqual(found["old"], [True])
        self.assertEqual((found["shown_after"], self.look("long")), ([], KEPT))
        self.assertEqual(self.result["crowd"], {"shown": 1, "old": [True]}, "a file with more in it than the ship")

    def test_paint_that_is_not_saved_stops_the_open(self) -> None:
        found = self.result["painted"]
        self.assertEqual(len(found["shown"]), 1, found["shown"])
        self.assertIn("not saved: My paint.", found["shown"][0])
        self.assertEqual((found["old"], found["dirty"]), ([True], True), "the old session is still open")
        self.assertEqual((found["shown_after"], found["new"], found["pixel"]), ([], [False], 0.5), "after a pack and the button")

    def test_a_ship_that_the_user_hid_as_a_whole_stays_hidden(self) -> None:
        self.assertEqual(self.result["away"], {
            "shown": [], "old": [False], "collection": [False, True],
            "layers": {"ViewLayer": [False, True, True], "Second": [True, False, False]}})

    def test_what_the_add_on_hides_is_not_the_work_of_the_user(self) -> None:
        self.assertEqual(self.result["marked"], {
            "starbreaker_stowed_hidden": [False, False], "starbreaker_pilot_view_hidden": [True, False],
            "starbreaker_paint_hidden": [False, False], "starbreaker_paint_hidden and the user": [False, True],
            "starbreaker_projected_decals_off": [False, False], "starbreaker_projected_decals_off and the user": [False, True],
            "mine": [True, True]})

    def test_the_yes_of_the_button_does_not_stay_after_a_fault(self) -> None:
        found = self.result["yes"]
        self.assertEqual((found["shown"], found["left"]), (1, 0))
        self.assertIn("does not say how it was exported", found["message"])

    def test_a_bake_holds_the_swap_back(self) -> None:
        self.assertEqual(self.result["waits"], [True, True, False])

    def test_the_swap_does_not_write_through_a_link(self) -> None:
        self.assertEqual(self.result["linked"], {
            "shown": [], "old": [False], "others": [True, True], "copy": True, "work": []})

    def test_a_stamp_is_a_regular_file_of_a_normal_size(self) -> None:
        self.assertEqual(self.result["stamps"], [True, False, False, False], "a stamp, a big file, a link, a pipe")

    def test_a_ship_with_no_stamp_keeps_the_message(self) -> None:
        found = self.result["plain"]
        self.assertEqual((len(found["shown"]), found["waiting"]), (1, 0))
        self.assertTrue(found["shown"][0].startswith("This file is from an old export. Export plain again"), found["shown"])


if __name__ == "__main__":
    unittest.main()
