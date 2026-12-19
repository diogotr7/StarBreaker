"""The character builder panel in headless Blender: New, import, undo, replace, save.

Runs `character_panel_blender_probe.py` when `BLENDER_BIN` names Blender (else
skipped). A fake `starbreaker` program answers with the synthetic package the
probe writes. A snap Blender has its own `/tmp`: set `TMPDIR` to a folder under
your home.
"""

from __future__ import annotations

import json
import os
import stat
import subprocess
import sys
import tempfile
import textwrap
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).parent))
import blender_user_config  # noqa: E402

PROBE = Path(__file__).with_name("character_panel_blender_probe.py")
BLENDER = Path(os.environ.get("BLENDER_BIN", r"C:\Program Files\Blender Foundation\Blender 5.1\blender.exe"))

# Fake `character build`: the package of the requested name, with a build record.
FAKE = textwrap.dedent(
    """
    import json, sys
    args = dict(a[2:].split("=", 1) for a in sys.argv[1:] if a.startswith("--") and "=" in a)
    root = sys.argv[-1]
    package = args["package"] + "_LOD0_TEX" + args["texture-mip"]
    build = {"version": 1, "gender": args["gender"].title(),
             "source": {"kind": "default", "file": "Data\\\\Libs\\\\x.chf", "sha256": "0"}}
    print(json.dumps({"schema": "starbreaker.character_build", "version": 5, "ok": True,
                      "export_root": root, "package": args["package"],
                      "scene": "Packages/" + package + "/scene.json", "created": True,
                      "build": build, "files": {"written": [], "kept": []}, "errors": []}))
    """
)


@unittest.skipUnless(BLENDER.is_file(), "Blender is not installed")
class CharacterPanelBlenderTests(unittest.TestCase):
    def _run(self, fake: Path, export_root: Path) -> subprocess.CompletedProcess:
        return subprocess.run(
            [str(BLENDER), "-b", "--factory-startup", "--python-exit-code", "1",
             "--python", str(PROBE), "--", str(fake), str(export_root)],
            capture_output=True, text=True, timeout=300,
            env=blender_user_config.env(export_root.parent / "blender_config"),
        )

    def test_new_character_import_undo_replace_and_save(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            fake = Path(tmp) / "starbreaker"
            fake.write_text(f"#!{sys.executable}\n{FAKE}")
            fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
            export_root = Path(tmp) / "export"
            # The user's own config (WOR-2049): it remembers a folder that exists.
            real_config = Path(tmp) / "real_config"
            remembered = real_config / "starbreaker" / "character_builder.json"
            remembered.parent.mkdir(parents=True)
            remembered.write_text(json.dumps({"export_root": str(Path(tmp))}))
            before = remembered.read_bytes()
            with mock.patch.dict(os.environ, {"BLENDER_USER_CONFIG": str(real_config)}):
                done = self._run(fake, export_root)
            after = remembered.read_bytes()
            resolved_root = str(export_root.resolve())
        output = done.stdout[-3000:] + done.stderr[-3000:]
        self.assertEqual(after, before, "the probe wrote the user's remembered export folder")
        line = next((r for r in done.stdout.splitlines() if r.startswith("RESULT ")), None)
        self.assertIsNotNone(line, output)
        out = json.loads(line[len("RESULT "):])

        self.assertIn("Choose an export folder", out["no_folder"])

        male = out["male"]
        self.assertEqual(out["male_status"], "Added default_male to the scene.")
        self.assertEqual(male["roots"], ["StarBreaker default_male_LOD0_TEX0"])
        self.assertEqual(male["state_root"], "StarBreaker default_male_LOD0_TEX0")
        self.assertEqual(male["export_root"], resolved_root)
        self.assertEqual(male["armatures"], ["default_male_LOD0_TEX0_armature"])
        self.assertEqual(male["skinned"], ["default_male_LOD0_TEX0_body"])
        self.assertTrue(male["user_object"])
        # Only the package collection is added; the file's empty collection is dropped.
        self.assertEqual(male["collections"], ["Collection", "StarBreaker default_male_LOD0_TEX0"])
        self.assertEqual(male["build"]["gender"], "Male")

        # One undo step removes the import and its state, and nothing else.
        undone = out["after_undo"]
        self.assertEqual(undone["roots"], [])
        self.assertIsNone(undone["state_root"])
        self.assertTrue(undone["user_object"])
        self.assertEqual(out["after_redo"]["roots"], male["roots"])

        female = out["female"]
        self.assertEqual(female["roots"], ["StarBreaker default_female_LOD0_TEX0"])
        self.assertEqual(female["armatures"], ["default_female_LOD0_TEX0_armature"])
        self.assertNotIn("StarBreaker default_male_LOD0_TEX0", female["collections"])
        self.assertTrue(female["user_object"])

        self.assertEqual(out["outfit_after_replace"], [])

        # A failure after the append (here: the material refresh) changes nothing.
        failed = out["after_failure"]
        self.assertIn("could not be added to the scene: probe: refresh failed", out["failed_status"])
        for key in ("roots", "state_root", "armatures", "collections", "scene_collections", "body_meshes", "build"):
            self.assertEqual(failed[key], female[key], key)
        self.assertEqual(
            out["no_export_root"], "StarBreaker gave a result with no export folder or no scene."
        )

        reopened = out["reopened"]
        self.assertEqual(reopened["state_root"], "StarBreaker default_female_LOD0_TEX0")
        self.assertEqual(reopened["build"]["gender"], "Female")
        # The body mesh is linked from `Data/`, and resolves from the file saved elsewhere.
        self.assertEqual(reopened["body_meshes"], [["default_female_LOD0_TEX0_body", 3, True, False]])
        self.assertEqual(out["reopened_sections"], [True, True, False])


if __name__ == "__main__":
    unittest.main()
