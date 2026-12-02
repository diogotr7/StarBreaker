"""Translated shaders in Blender: the emitted node groups give the values of the graph.

Runs ``translated_blender_probe.py`` in headless Blender (skipped when Blender
is not installed; ``BLENDER_BIN`` names the program). The probe builds each
synthetic graph of ``shader_graph_samples`` with the add-on, renders each
surface value in Cycles at one point, and this test compares it with the
value that ``shader_graph_eval`` computes from the graph.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

PROBE = Path(__file__).resolve().parent / "translated_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class TranslatedBlenderTests(unittest.TestCase):
    def test_emitted_groups_give_the_values_of_the_graph(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=900,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        self.assertGreater(len(report["rows"]), 50)
        wrong = [
            f"{row['case']} / {row['output']}: got {row['got']}, want {row['want']}"
            for row in report["rows"]
            if any(abs(got - want) > row["tolerance"] for got, want in zip(row["got"], row["want"]))
        ]
        self.assertEqual(wrong, [], f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
