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

import shader_graph_samples as samples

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


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class ExportProbeRefusalTests(unittest.TestCase):
    def test_random_view_input_is_compared_with_the_sampled_dither(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            graphs = root / "Data/ShaderGraphs"
            graphs.mkdir(parents=True)
            graph = samples.view_dither()
            (graphs / (graph["variant_key"] + ".json")).write_text(json.dumps(graph))
            # Arbitrary synthetic control, not a copied game default.
            record = {"index": 0, "submaterial_name": "synthetic-dither", "shader_family": graph["family"],
                      "shader_graph": {"variant_key": graph["variant_key"], "values": {"Cut": 0.9}, "textures": {}}}
            (root / "Data/synthetic.materials.json").write_text(json.dumps({"submaterials": [record]}))
            result = root / "result.json"
            run = subprocess.run([BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE),
                                  "--", str(root), str(result)], capture_output=True, text=True, timeout=120)
            self.assertEqual(run.returncode, 0, run.stdout[-4000:] + run.stderr[-4000:])
            report = json.loads(result.read_text())
        self.assertNotIn("error", report["variants"][0])
        self.assertGreater(report["variants"][0]["points"], 0)
        self.assertEqual(wrong_rows(report), [])

    def test_an_object_with_no_ui_image_renders_the_no_image_render_target(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            graphs = root / "Data/ShaderGraphs"
            graphs.mkdir(parents=True)
            # Arbitrary synthetic graph values, not copied game defaults.
            valid = samples.document("synthetic-valid", [], [], {"emission": [0.2, 0.3, 0.4], "lighting_type": "unlit"})
            missing = samples.document("synthetic-missing-image", [samples.UV, samples.texture("Map", "srgb")],
                [{"id": "read", "op": "sample", "args": [{"input": "UV"}], "texture": "Map"}],
                {"emission": {"op": "read", "output": "color"}, "lighting_type": "unlit"})
            glass = samples.document("synthetic-a-glass", [
                {"name": "Glass", "class": "palette_entry", "type": "vector", "entry": 1, "part": "glass"}], [],
                {"emission": {"input": "Glass"}, "lighting_type": "unlit"})
            for graph in (valid, missing, glass):
                graph["family"] = "DisplayScreen"
                (graphs / (graph["variant_key"] + ".json")).write_text(json.dumps(graph))
            records = [{"index": i, "submaterial_name": graph["variant_key"], "shader_family": "DisplayScreen",
                        "shader_graph": {"variant_key": graph["variant_key"], "values": {},
                                         "textures": {"Map": "$RenderToTexture"} if graph is missing else {}}}
                       for i, graph in enumerate((valid, missing, glass))]
            (root / "Data/synthetic.materials.json").write_text(json.dumps({"submaterials": records}))
            result = root / "result.json"
            run = subprocess.run([BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE),
                                  "--", str(root), str(result)], capture_output=True, text=True, timeout=120)
            self.assertEqual(run.returncode, 0, run.stdout[-4000:] + run.stderr[-4000:])
            report = json.loads(result.read_text())
        variants = {v["variant_key"]: v for v in report["variants"]}
        # WOR-1416: the graph is built and its render target is the image with all channels 0.
        for key in ("synthetic-missing-image", "synthetic-valid"):
            self.assertNotIn("error", variants[key])
            self.assertGreater(variants[key]["points"], 0)
        self.assertEqual(wrong_rows(report), [])


if __name__ == "__main__":
    unittest.main()
