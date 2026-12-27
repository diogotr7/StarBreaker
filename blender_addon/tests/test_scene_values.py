"""The scene values that a shader reads at render time (WOR-4100).

The exporter's table (``crates/starbreaker-nodes/src/scene_value.rs``) and the add-on's settings have
the same names and start values. ``scene_values_blender_probe.py``, a unittest of its own, runs in
headless Blender (skipped when Blender is not installed; ``BLENDER_BIN`` names the program). A snap
Blender has its own ``/tmp``: set ``TMPDIR`` to a folder under your home.
"""

from __future__ import annotations

import json
import math
import os
import re
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import blender_user_config
import fake_nodes

fake_nodes.install()

from starbreaker_addon.runtime import constants  # noqa: E402
from starbreaker_addon.runtime.auto_exposure import MIDDLE_GREY  # noqa: E402
from starbreaker_addon.runtime.importer import emission_gate, graph_emit  # noqa: E402

TABLE = Path(__file__).resolve().parents[2] / "crates" / "starbreaker-nodes" / "src" / "scene_value.rs"
PROBE = Path(__file__).resolve().parent / "scene_values_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


class SceneValueTests(unittest.TestCase):
    def test_the_exporter_writes_the_values_that_the_add_on_reads(self) -> None:
        source = TABLE.read_text(encoding="utf-8")
        grey = float(re.search(r"const MIDDLE_GREY: f64 = ([\d.]+);", source)[1])
        self.assertEqual((grey, constants.SCENE_ADAPTED_LUMINANCE_DEFAULT), (MIDDLE_GREY, MIDDLE_GREY))
        rows = dict(re.findall(r'^    \w+: "(\w+)" = (.+);$', source, re.MULTILINE))
        self.assertEqual(rows, {
            constants.SCENE_GAME_MATCH_FLAG_PROP: "0.0",
            constants.SCENE_SEASON_PROP: "0.0",
            constants.SCENE_ADAPTED_LUMINANCE_PROP: "MIDDLE_GREY",
            constants.SCENE_MEAN_LOG_LUMINANCE_PROP: "MIDDLE_GREY.log2()",
        })
        self.assertEqual(set(rows), {emission_gate.SCENE_GAME_MATCH_FLAG_PROP, *graph_emit.SCENE_VIEW_INPUTS.values()})


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class SceneValueBlenderTests(unittest.TestCase):
    def test_the_probe_passes_in_blender(self) -> None:
        with tempfile.TemporaryDirectory(dir=os.environ.get("TMPDIR")) as directory:
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", directory],
                capture_output=True, text=True, timeout=600, env=blender_user_config.env(Path(directory) / "config"),
            )
            result = Path(directory) / "result.json"
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
            self.assertTrue(report["good"], run.stderr[-6000:])
            self.assertEqual(report["run"], 7)


if __name__ == "__main__":
    unittest.main()
