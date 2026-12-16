"""Translated shaders: the UV change of one pixel of contract version 12 (WOR-2102).

The reader accepts a graph that reads ``uv_pixel_x`` and ``uv_pixel_y`` (fixture
``uv_pixel.json``), and the plan binds it. The Blender test runs
``uv_pixel_blender_probe.py`` (skipped when Blender is not installed; ``BLENDER_BIN``
names the program): the nodes of ``graph_emit_pixel`` must give the UV change from
one rendered pixel to the next, for a tilted, turned and scaled plane with a skewed UV
map, from the front and from the back, through the camera drivers.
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

FIXTURE = base.FIXTURES / "valid" / "uv_pixel.json"
PROBE = Path(__file__).resolve().parent / "uv_pixel_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


class UvPixelPlanTests(unittest.TestCase):
    def test_a_graph_that_reads_the_uv_pixel_change_is_bound(self) -> None:
        graph = shader_graph.parse_graph(json.loads(FIXTURE.read_text(encoding="utf-8")))
        self.assertEqual(sorted(item.attribute for item in graph.inputs), ["uv_pixel_x", "uv_pixel_y"])
        binding = planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": "uv_pixel"}})
        planning.check_binding(graph, binding, None)
        self.assertTrue({"uv_pixel_x", "uv_pixel_y"} <= planning.MESH_ATTRIBUTE_SOURCES)


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class UvPixelBlenderTests(unittest.TestCase):
    def test_the_nodes_give_the_uv_change_of_one_rendered_pixel(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        self.assertEqual({row["case"] for row in report["rows"]}, {"front", "back"})
        self.assertGreater(len(report["rows"]), 100)
        wrong = []
        for row in report["rows"]:
            for axis in ("x", "y"):
                want, got = row[f"want_{axis}"], row[f"got_{axis}"]
                scale = max(abs(v) for v in want)
                # 256 samples a pixel and a 4-pixel difference: well under 1 % noise;
                # the perspective curve of the difference is under 1 %.
                if any(abs(g - w) > 0.03 * scale for g, w in zip(got, want)):
                    wrong.append(f"{row['case']} {row['pixel']} {axis}: got {got}, want {want}")
        self.assertEqual(wrong, [], f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
