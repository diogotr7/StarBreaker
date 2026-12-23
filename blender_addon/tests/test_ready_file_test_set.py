"""``scripts/ready_file_test_set.py`` (WOR-3339) without Blender: what each scene must show, and
that one bad step fails the whole command."""

from __future__ import annotations

import contextlib
import io
import sys
import tempfile
import unittest
from pathlib import Path
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent.parent / "scripts"))
import ready_file_test_set as test_set  # noqa: E402


class ReadyFileTestSetTests(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)

    def run_set(self, *options: str, exports: bool = True, fail: str = "") -> tuple[int, list[list[str]]]:
        """Run the command with each program replaced: it fails when ``fail`` is in its arguments."""
        if exports:
            for scene in test_set.TEST_SET:
                path = test_set.scene_path(self.folder, scene)
                path.parent.mkdir(parents=True)
                path.touch()
        commands: list[list[str]] = []

        def program(command, log):
            commands.append([str(part) for part in command])
            return int(bool(fail) and any(fail in part for part in commands[-1]))

        with mock.patch.object(test_set, "run", program), contextlib.redirect_stdout(io.StringIO()):
            code = test_set.main([str(self.folder), "--blender", "blender", *options])
        return code, commands

    def test_every_scene_names_what_it_must_show(self) -> None:
        shown = {feature for scene in test_set.TEST_SET for feature in scene.require}
        self.assertTrue(all(scene.require for scene in test_set.TEST_SET))
        self.assertLessEqual({"rooms", "skybox", "projected_decals"}, shown)

    def test_each_scene_is_built_twice_and_checked_with_its_features(self) -> None:
        code, commands = self.run_set()
        self.assertEqual(code, 0)
        self.assertEqual(len(commands), 3 * len(test_set.TEST_SET))
        checks = [command for command in commands if "--require" in command]
        self.assertEqual(sorted(command[command.index("--require") + 1] for command in checks),
                         sorted(",".join(scene.require) for scene in test_set.TEST_SET))

    def test_a_failed_step_fails_the_command(self) -> None:
        self.assertEqual(self.run_set(fail="-again.blend")[0], 1)
        self.assertEqual(self.run_set("--only", "avenger", exports=False, fail="--require")[0], 1)

    def test_a_missing_export_is_not_a_pass(self) -> None:
        code, commands = self.run_set(exports=False)
        self.assertEqual((code, commands), (1, []))

    def test_an_unknown_scene_name_is_an_error(self) -> None:
        with self.assertRaises(SystemExit), mock.patch("sys.stderr"):
            self.run_set("--only", "avengr")


if __name__ == "__main__":
    unittest.main()
