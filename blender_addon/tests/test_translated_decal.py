"""Translated shaders: the palette part ``decal`` (contract version 3).

A ``palette_entry`` input with part ``decal`` is a decal colour of the tint
palette: entry 1, 2, 3 is the colour for the red, green and blue channel of a
stencil texture. The material links it from the palette group, as the other
parts. Stub suite (no Blender), with the helpers of ``test_translated.py``.
"""

from __future__ import annotations

import types
import unittest

import shader_graph_samples as samples
import test_translated as base

planning = base.planning
shader_graph = base.shader_graph
translated = base.translated


def decal_entry(entry: int) -> dict:
    return {"name": f"Palette Entry {entry} Decal", "class": "palette_entry", "type": "vector", "entry": entry, "part": "decal"}


def decal_graph() -> dict:
    """The albedo is the sum of the three decal colours, each scaled by a different amount."""
    inputs = [decal_entry(entry) for entry in (1, 2, 3)]
    ops = [
        {"id": "red", "op": "scale", "args": [{"input": "Palette Entry 1 Decal"}, 0.5]},
        {"id": "green", "op": "vmadd", "args": [{"input": "Palette Entry 2 Decal"}, [0.25, 0.25, 0.25], {"op": "red"}]},
        {"id": "sum", "op": "vadd", "args": [{"op": "green"}, {"input": "Palette Entry 3 Decal"}]},
    ]
    return samples.document("decal", inputs, ops, {"albedo": {"op": "sum"}})


class DecalReaderTests(unittest.TestCase):
    def test_the_reader_accepts_a_decal_part(self) -> None:
        graph = shader_graph.parse_graph(decal_graph())
        self.assertEqual([(i.entry, i.part, i.value_type) for i in graph.inputs], [(n, "decal", "vector") for n in (1, 2, 3)])

    def test_a_decal_part_with_the_type_float_is_refused(self) -> None:
        document = samples.document("decal-float", [{**decal_entry(1), "type": "float"}], [], {})
        with self.assertRaises(shader_graph.GraphError) as raised:
            shader_graph.parse_graph(document)
        self.assertEqual(raised.exception.code, "type_mismatch")


class DecalBindingTests(unittest.TestCase):
    def test_each_entry_reads_the_decal_colour_of_its_stencil_channel(self) -> None:
        self.assertEqual([planning.palette_output(n, "decal") for n in (1, 2, 3)], ["Decal Red", "Decal Green", "Decal Blue"])
        self.assertEqual(planning.palette_output(2, "diffuse"), "Secondary")
        self.assertEqual(planning.palette_output(3, "gloss"), "Tertiary Glossiness")

    def test_the_palette_parts_have_a_decal_only_for_a_decal_colour_of_the_palette(self) -> None:
        palette = types.SimpleNamespace(id="palette/test", raw={}, decal_red=(1.0, 0.0, 0.0), decal_green=None, decal_blue=(0.0, 0.0, 1.0))
        parts = translated._palette_parts(palette)
        self.assertEqual({channel: "decal" in parts[channel] for channel in parts}, {"primary": True, "secondary": False, "tertiary": True})

    def test_a_palette_with_no_decal_colour_refuses_the_material(self) -> None:
        graph = shader_graph.parse_graph(decal_graph())
        binding = planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": "decal"}})
        parts = {"primary": {"diffuse", "decal"}, "secondary": {"diffuse"}, "tertiary": {"diffuse", "decal"}}
        with self.assertRaises(planning.TranslationRefused) as caught:
            planning.check_binding(graph, binding, parts)
        self.assertEqual(caught.exception.reason, "the palette has no decal green colour: the package needs a new export")
        parts["secondary"].add("decal")
        planning.check_binding(graph, binding, parts)


class DecalMaterialTests(base.TranslatedCase):
    def test_entry_n_decal_is_a_link_from_the_decal_output_of_the_palette_group(self) -> None:
        material, built = self.build(base.Importer(self.root), self.record(decal_graph()), palette=self.palette)
        self.assertTrue(built)
        stage = next(n for n in material.node_tree.nodes if getattr(n.node_tree, "name", "").startswith("SB Synthetic decal"))
        for entry, output in ((1, "Decal Red"), (2, "Decal Green"), (3, "Decal Blue")):
            source = stage.inputs[f"Palette Entry {entry} Decal"].links[0].from_socket
            self.assertEqual((source.node.node_tree.name, source.name), ("StarBreaker Palette test", output))

    def test_the_decal_colours_give_the_value_of_the_graph(self) -> None:
        self.assert_same_as_graph(decal_graph(), {}, palette=self.palette)

    def test_a_palette_with_no_decal_colour_builds_the_hand_port(self) -> None:
        importer = base.Importer(self.root)
        palette = types.SimpleNamespace(id="palette/plain", raw={}, decal_red=None, decal_green=None, decal_blue=None)
        _, built = self.build(importer, self.record(decal_graph()), "plain", palette=palette)
        self.assertFalse(built)
        report = importer.publish_translation_report()
        reasons = {entry["material"]: entry["reason"] for entry in report["fallbacks"]}
        self.assertEqual(reasons["plain"], "the palette has no decal red colour: the package needs a new export")


if __name__ == "__main__":
    unittest.main()
