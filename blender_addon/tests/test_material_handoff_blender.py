"""A package file with finished and empty slots, opened and completed in Blender (WOR-3217, WOR-3924).

Runs ``material_handoff_blender_probe.py`` in headless Blender (skipped when Blender is not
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

PROBE = Path(__file__).resolve().parent / "material_handoff_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


def check(case: unittest.TestCase, report: dict) -> None:
    """The result file of the probe. Also for a result that a queued job wrote."""
    for name, load in report.items():
        with case.subTest(name):
            case.assertEqual((load["after"], load["new_materials"]), (load["before"], 0), "the add-on makes no material")

    for name in ("no_mark", "older_version"):  # an old export: nothing runs
        case.assertEqual((report[name]["ran"], report[name]["depth"]), ([], 8), name)
    case.assertIsNone(report["no_mark"]["ready"])
    case.assertNotIn("transparent_depth", report["older_version"]["ready"]["passes"])

    case.assertEqual((report["finished"]["ran"], report["finished"]["depth"]), ([], 8))
    for name in ("open_pass", "empty_slot"):
        case.assertEqual((report[name]["ran"], report[name]["depth"]), (["transparent_depth"], 1024), name)
        case.assertEqual(report[name]["ready"]["passes"]["transparent_depth"], 1, name)
        case.assertEqual(report[f"{name}_reopened"]["ran"], [], name)
    hull, trim = report["empty_slot"]["after"]
    case.assertGreater(hull["nodes"], 0)
    case.assertTrue(hull["writer"].startswith("exporter:"))
    case.assertEqual((trim["nodes"], trim["writer"]), (0, None), "an empty slot stays")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class MaterialHandoffBlenderTests(unittest.TestCase):
    def test_only_the_open_passes_run_and_no_slot_changes(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", directory],
                capture_output=True, text=True, timeout=600, env=blender_user_config.env(Path(directory) / "config"),
            )
            result = Path(directory) / "result.json"
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            check(self, json.loads(result.read_text(encoding="utf-8")))


if __name__ == "__main__":
    unittest.main()
