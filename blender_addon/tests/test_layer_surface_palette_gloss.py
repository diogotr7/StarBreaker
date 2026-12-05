"""The LayerSurface group gets the palette gloss only when the package has it.

In the game the palette gloss multiplies the layer smoothness (HardSurface
graph: ``Primary Gloss * Palette Entry 1 Gloss``), so a gloss of 0 is a fully
rough surface. An older package has no palette gloss. The add-on does not
invent one: ``Palette Gloss Weight`` is 0 and the group does not apply the
palette gloss. ``test_layer_surface_detail_overlay.py`` checks the group maths
in Blender.

Stub suite (no Blender): ``fake_nodes`` stands in for the node API.
"""

from __future__ import annotations

import types
import unittest

import fake_nodes

bpy = fake_nodes.install()

from starbreaker_addon.runtime.importer.palette import PaletteMixin  # noqa: E402

INPUTS = ("Palette Color", "Palette Glossiness", "Palette Gloss Weight", "Palette Specular")


def palette(primary_gloss: float | None) -> types.SimpleNamespace:
    finish = {"primary": {"specular": [0.1, 0.1, 0.1], "glossiness": primary_gloss}}
    return types.SimpleNamespace(id="palette/test", raw={"finish": finish})


class Importer(PaletteMixin):
    def _set_socket_default(self, socket, value) -> None:
        if socket is not None and hasattr(socket, "default_value"):
            socket.default_value = value


class PaletteGlossDefaultsCase(unittest.TestCase):
    def setUp(self) -> None:
        fake_nodes.install(self)
        tree = bpy.data.node_groups.new("StarBreaker Runtime LayerSurface", "ShaderNodeTree")
        for name in INPUTS:
            tree.interface.new_socket(
                name=name, in_out="INPUT", socket_type="NodeSocketColor" if name == "Palette Color" else "NodeSocketFloat"
            )
        material = fake_nodes.Material("hull")
        self.node = material.node_tree.nodes.new("ShaderNodeGroup")
        self.node.node_tree = tree
        # The fake node has no ID properties; the importer reads this one with get().
        self.node.get = {"starbreaker_palette_finish_channel": "primary"}.get

    def defaults(self, gloss: float | None) -> tuple[float, float]:
        Importer()._update_layer_surface_palette_defaults(self.node, palette(gloss))
        return self.node.inputs["Palette Glossiness"].default_value, self.node.inputs["Palette Gloss Weight"].default_value

    def test_a_palette_gloss_is_applied(self) -> None:
        self.assertEqual(self.defaults(0.39), (0.39, 1.0))

    def test_a_palette_gloss_of_zero_is_a_value(self) -> None:
        self.assertEqual(self.defaults(0.0), (0.0, 1.0))

    def test_a_missing_palette_gloss_is_not_applied(self) -> None:
        self.assertEqual(self.defaults(None)[1], 0.0)

    def test_a_palette_change_to_a_package_without_gloss_stops_applying_it(self) -> None:
        self.defaults(0.6)
        self.assertEqual(self.defaults(None)[1], 0.0)


if __name__ == "__main__":
    unittest.main()
