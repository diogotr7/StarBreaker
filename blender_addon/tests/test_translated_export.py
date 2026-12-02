"""Translated shaders in Blender, with the graphs of a real export.

Runs ``translated_export_probe.py`` in headless Blender. The export is game
data, so the test is skipped unless ``STARBREAKER_SHADER_GRAPH_EXPORT`` names
the root of an export that has shader graphs (and Blender is installed;
``BLENDER_BIN`` names the program). ``test_translated_blender.py`` is the
same check with synthetic graphs, and it always runs.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "translated_export_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")
EXPORT = os.environ.get("STARBREAKER_SHADER_GRAPH_EXPORT")


def wrong_rows(report: dict) -> list[str]:
    return [
        f"{row['case']} / {row['output']}: got {row['got']}, want {row['want']}"
        for row in report["rows"]
        if any(not abs(got - want) <= row["tolerance"] * max(1.0, abs(want)) for got, want in zip(row["got"], row["want"]))
    ]


@unittest.skipUnless(EXPORT and BLENDER and Path(BLENDER).is_file(), "requires an export with shader graphs and Blender")
class TranslatedExportTests(unittest.TestCase):
    def test_emitted_groups_give_the_values_of_the_exported_graphs(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", EXPORT, str(result)],
                capture_output=True, text=True, timeout=6 * 3600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        output = run.stdout + run.stderr
        self.assertNotIn("stack space", output, "Cycles: a shader is too large for the SVM stack")
        # Without this, a texture that Cycles could not open shows as a wrong value.
        self.assertNotRegex(output, r"Image file .* failed to (load|open)", "Cycles could not read an image of the export")
        self.assertGreater(len(report["variants"]), 0)
        for variant in report["variants"]:
            with self.subTest(variant=variant["variant_key"]):
                self.assertNotIn("error", variant)
                self.assertTrue(variant["complete_material_is_finite"])
                self.assertGreater(variant["points"], 0, "each point was set aside")
        self.assertEqual(wrong_rows(report), [], f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
