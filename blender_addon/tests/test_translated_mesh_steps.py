"""Translated shaders: the mesh steps of contract version 10 (WOR-1219).

The reader accepts a graph that reads ``position_step_x`` and the five other
step attributes (fixture ``mesh_steps.json``), the plan binds it, and
``graph_emit`` makes each step from the point attribute that the exporter
writes. The stub tests use the helpers of ``test_translated.py``; the Blender
test runs ``mesh_steps_blender_probe.py`` (skipped when Blender is not
installed; ``BLENDER_BIN`` names the program) and compares the rendered steps,
with the handedness flip, against the contract.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import test_translated as base

planning = base.planning
shader_graph = base.shader_graph

FIXTURE = base.FIXTURES / "valid" / "mesh_steps.json"
STEPS = ("position_step_x", "position_step_y", "uv_step_x", "uv_step_y", "uv2_step_x", "uv2_step_y")
PROBE = Path(__file__).resolve().parent / "mesh_steps_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


class MeshStepsPlanTests(unittest.TestCase):
    def test_the_reader_accepts_the_six_step_attributes(self) -> None:
        graph = shader_graph.parse_graph(json.loads(FIXTURE.read_text(encoding="utf-8")))
        self.assertEqual(sorted(item.attribute for item in graph.inputs), sorted(STEPS))

    def test_a_graph_that_reads_the_steps_is_bound(self) -> None:
        graph = shader_graph.parse_graph(json.loads(FIXTURE.read_text(encoding="utf-8")))
        binding = planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": "mesh_steps"}})
        planning.check_binding(graph, binding, None)
        self.assertTrue(set(STEPS) <= planning.MESH_ATTRIBUTE_SOURCES)


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class MeshStepsBlenderTests(unittest.TestCase):
    def test_rendered_steps_are_in_world_axes_and_turn_as_the_screen(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        # 2 graphs x 3 objects x 2 faces x 3 outputs.
        self.assertEqual(len(report["rows"]), 36)
        wrong = [
            f"{row['case']} / {row['output']}: got {row['got']}, want {row['want']}"
            for row in report["rows"]
            if any(abs(got - want) > row["tolerance"] for got, want in zip(row["got"], row["want"]))
        ]
        self.assertEqual(wrong, [], f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
