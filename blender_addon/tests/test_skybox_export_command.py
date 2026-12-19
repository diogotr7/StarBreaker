"""The Export System Skies button's call of `starbreaker skybox export` (WOR-2494), without Blender.

The argument list (no shell), the stderr progress lines, the result message,
and one run of a fake program through `CliJob` as the modal operator runs it.
"""

from __future__ import annotations

import importlib
import json
import sys
import tempfile
import textwrap
import time
import types
import unittest
from pathlib import Path

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
PKG = "sb_skybox_export_addon"


def _load():
    # A private package: the add-on and character __init__ need Blender (or another
    # test's bpy stub would let them half-load), the modules under test do not.
    for name, path in ((PKG, ADDON), (PKG + ".character", ADDON / "character")):
        package = types.ModuleType(name)
        package.__path__ = [str(path)]
        sys.modules[name] = package
    return (
        importlib.import_module(PKG + ".skybox_export_command"),
        importlib.import_module(PKG + ".character.cli_command"),
        importlib.import_module(PKG + ".character.cli_job"),
    )


command, cli_command, cli_job = _load()

INDEX = {"skyboxes": [
    {"system": "nyx", "world": {"environment": "Data/Skies/nyx.world.exr"}},
    {"system": "pyro", "world": {"environment": "Data/Skies/pyro.world.exr"}},
    {"system": "castra", "container": "Data/castra.socpak", "error": "no sky cards"},
]}


class ArgumentTests(unittest.TestCase):
    def test_arguments_name_the_export_root_after_the_options(self):
        self.assertEqual(
            command.skybox_export_arguments("sb", "/x/root", "/p/Data.p4k"),
            ["sb", "skybox", "export", "--p4k=/p/Data.p4k", "--", "/x/root"],
        )
        self.assertEqual(command.skybox_export_arguments("sb", "-root"), ["sb", "skybox", "export", "--", "-root"])

    def test_no_export_root_is_refused(self):
        with self.assertRaises(cli_command.InvalidRequest):
            command.skybox_export_arguments("sb", "")


class ProgressTests(unittest.TestCase):
    def test_progress_lines(self):
        self.assertEqual(command.parse_progress("skybox: 1/4 baking the pyro sky"), (0.25, "baking the pyro sky"))
        self.assertEqual(command.parse_progress("skybox: finding the system skies"), (None, "finding the system skies"))
        self.assertEqual(command.parse_progress("skybox: 0/0 baking"), (None, "baking"))

    def test_other_lines_are_not_progress(self):
        for line in ("warning: castra sky not baked: x", "", "error: no p4k", "skyboxes: 1/2"):
            self.assertIsNone(command.parse_progress(line), line)


class ResultTests(unittest.TestCase):
    def test_success_names_baked_and_refused_systems(self):
        result = command.parse_skybox_export(json.dumps(INDEX), 0, "")
        self.assertTrue(result.ok)
        self.assertEqual(result.data, INDEX)
        self.assertEqual(result.message, "Exported 2 system skies: nyx, pyro. Not baked: castra (see the system console).")

    def test_failure_shows_the_error_line(self):
        result = command.parse_skybox_export("", 1, "skybox: finding the system skies\nerror: P4k required")
        self.assertFalse(result.ok)
        self.assertEqual(result.message, "The system sky export failed (exit code 1): error: P4k required")

    def test_bad_output_is_a_failure(self):
        for stdout in ("not json", "{}", "[]"):
            self.assertFalse(command.parse_skybox_export(stdout, 0, "").ok, stdout)


class JobTests(unittest.TestCase):
    def test_job_reports_progress_then_the_result(self):
        with tempfile.TemporaryDirectory() as folder:
            fake = Path(folder) / "fake_skybox.py"
            fake.write_text(textwrap.dedent(f"""
                import json, sys, time
                assert sys.argv[1:4] == ["skybox", "export", "--"], sys.argv
                print("skybox: 1/2 baking the nyx sky", file=sys.stderr, flush=True)
                time.sleep(0.2)
                print(json.dumps({json.dumps(INDEX)!s}))
            """))
            job = cli_job.CliJob.start(
                [sys.executable, str(fake), "skybox", "export", "--", folder],
                command.parse_skybox_export,
            )
            deadline = time.monotonic() + 20
            result = None
            while result is None and time.monotonic() < deadline:
                result = job.poll()
                time.sleep(0.02)
        self.assertIsNotNone(result)
        self.assertTrue(result.ok, result.message)
        self.assertEqual(command.parse_progress(job.log.splitlines()[0]), (0.5, "baking the nyx sky"))


if __name__ == "__main__":
    unittest.main()
