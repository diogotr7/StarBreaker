"""A material that reads a palette finish that the package does not have is reported.

Stub suite (no Blender): ``fake_nodes`` stands in for the node API. The report
is on the package root, by material. ``test_palette_group_blender.py`` checks
the palette group itself in Blender.
"""

from __future__ import annotations

import contextlib
import io
import json
import types
import unittest

import fake_nodes

bpy = fake_nodes.install()

from starbreaker_addon.runtime.constants import PROP_PALETTE_FINISH_REPORT  # noqa: E402
from starbreaker_addon.runtime.importer.palette import PaletteMixin  # noqa: E402

SOCKETS = ("Primary", "Primary SpecColor", "Primary Glossiness", "Secondary Glossiness")


def palette(palette_id: str, primary_gloss: float | None) -> types.SimpleNamespace:
    finish = {
        "primary": {"specular": [0.1, 0.1, 0.1], "glossiness": primary_gloss},
        "secondary": {"specular": [0.1, 0.1, 0.1], "glossiness": None},
    }
    return types.SimpleNamespace(id=palette_id, raw={"finish": finish})


class Importer(PaletteMixin):
    def __init__(self) -> None:
        self.package_root: dict = {}


class PaletteFinishReportCase(unittest.TestCase):
    def setUp(self) -> None:
        fake_nodes.install(self)
        tree = bpy.data.node_groups.new("StarBreaker Palette test", "ShaderNodeTree")
        for name in SOCKETS:
            tree.interface.new_socket(name=name, in_out="OUTPUT", socket_type="NodeSocketFloat" if name.endswith("Glossiness") else "NodeSocketColor")
        self.material = fake_nodes.Material("hull")
        nodes, links = self.material.node_tree.nodes, self.material.node_tree.links
        group = nodes.new("ShaderNodeGroup")
        group.node_tree = tree
        # The material reads the primary colour, specular and gloss. It does not read the secondary gloss.
        for name in SOCKETS[:3]:
            links.new(group.outputs[name], nodes.new("ShaderNodeMath").inputs[0])

    def report(self, importer: Importer) -> dict:
        return json.loads(importer.package_root.get(PROP_PALETTE_FINISH_REPORT, "{}"))

    def test_a_material_that_reads_a_missing_gloss_is_reported_with_its_palette(self) -> None:
        importer = Importer()
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            importer._report_missing_palette_finish(self.material, palette("palette/old", None))
        self.assertEqual(self.report(importer), {"hull": {"palette": "palette/old", "missing": ["primary gloss"]}})
        for text in ("hull", "palette/old", "primary gloss", "Export the package again"):
            self.assertIn(text, printed.getvalue())

    def test_a_material_with_a_complete_finish_is_not_reported(self) -> None:
        importer = Importer()
        printed = io.StringIO()
        with contextlib.redirect_stdout(printed):
            importer._report_missing_palette_finish(self.material, palette("palette/new", 0.6))
        self.assertNotIn(PROP_PALETTE_FINISH_REPORT, importer.package_root)
        self.assertEqual(printed.getvalue(), "")

    def test_a_palette_change_updates_the_report(self) -> None:
        importer = Importer()
        with contextlib.redirect_stdout(io.StringIO()):
            importer._report_missing_palette_finish(self.material, palette("palette/old", None))
            importer._report_missing_palette_finish(self.material, palette("palette/new", 0.6))
        self.assertNotIn(PROP_PALETTE_FINISH_REPORT, importer.package_root)


if __name__ == "__main__":
    unittest.main()
