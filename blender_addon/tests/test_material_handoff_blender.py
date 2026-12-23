"""A package file with finished and empty slots, opened and loaded in Blender (WOR-3217).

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
AUTHORED, OTHER, VARIANT = [0.2, 0.4, 0.6], [0.7, 0.3, 0.1], [0.1, 0.8, 0.1]


def check(case: unittest.TestCase, report: dict) -> None:
    """The result file of the probe. Also for a result that a queued job wrote."""
    mixed = report["mixed"]
    case.assertEqual((mixed["dirty"], mixed["built"]), (1, 1))
    hull, trim = mixed["slots"]
    case.assertTrue(hull["kept_node"])
    case.assertEqual((hull["writer"], hull["identity"]), ("exporter:1", "exporter identity 0"))
    case.assertEqual((trim["writer"], trim["source"]), (None, "translated"))
    case.assertGreater(trim["nodes"], 0)
    case.assertEqual((mixed["depth"], mixed["ready"]), (1024, None))

    marked = report["mixed_marked"]
    case.assertTrue(marked["slots"][0]["kept_node"])
    case.assertEqual((marked["built"], marked["depth"], marked["ready"]["passes"]["transparent_depth"]), (1, 1024, 1))
    case.assertFalse(report["mixed_marked_reopened"]["needed"])
    case.assertTrue(report["mixed_marked_reopened"]["slots"][0]["kept_node"])

    empty = report["empty"]
    case.assertEqual((empty["dirty"], empty["built"], empty["ready"], empty["depth"]), (1, 2, None, 1024))
    case.assertEqual([slot["source"] for slot in empty["slots"]], ["translated"] * 2)

    open_pass = report["all_finished_open_pass"]
    case.assertEqual((open_pass["needed"], open_pass["dirty"], open_pass["built"]), (True, 0, 0))
    case.assertEqual((open_pass["depth"], open_pass["ready"]["passes"]["transparent_depth"]), (1024, 1))
    case.assertTrue(all(slot["kept_node"] for slot in open_pass["slots"]))
    case.assertFalse(report["all_finished_reopened"]["needed"])

    # Two finished materials of an older add-on share one group, and its socket list changed.
    links = open_pass["slots"][0]["shader_links"]
    case.assertIn("Surface", links)
    case.assertGreater(len(links), 1)
    for name, dirty in (("old_group", 1), ("old_group_two_objects", 2), ("old_group_stopped_reopened", 1)):
        with case.subTest(old_group=name):
            load = report[name]
            case.assertEqual((load["needed"], load["dirty"]), (True, dirty))
            rows = load["slots"] + load["other_slots"]
            case.assertEqual(len(rows), 2 if name == "old_group" else 4)
            case.assertEqual([row["shader_links"] for row in rows], [links] * len(rows))
            case.assertEqual([row["writer"] for row in rows], [None] * len(rows))
    case.assertEqual(report["old_group"]["built"], 2)
    case.assertFalse(report["old_group_reopened"]["needed"])
    case.assertEqual(report["old_group_stopped"]["other_slots"], [], "Esc came before the second object")

    paint = report["paint"]
    for name, colour, sidecar in (("other", OTHER, "ship"), ("authored", AUTHORED, "ship"),
                                  ("variant", VARIANT, "paint"), ("authored again", AUTHORED, "ship")):
        with case.subTest(paint=name):
            case.assertEqual([slot["colour"] for slot in paint[name]["slots"]], [colour] * 2)
            case.assertEqual([slot["source"] for slot in paint[name]["slots"]], ["translated"] * 2)
            case.assertEqual(paint[name]["sidecar"], f"Data/{sidecar}.materials.json")
    case.assertTrue(all(slot["kept_node"] for slot in paint["other"]["slots"]), "a palette change edits in place")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class MaterialHandoffBlenderTests(unittest.TestCase):
    def test_finished_slots_are_kept_and_painted(self) -> None:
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
