"""Translated shaders: the palette part ``glass`` (contract version 5).

A ``palette_entry`` input with part ``glass`` is the glass colour of the tint
palette, one per palette (entry 1). The material links it from the output
``Glass Color`` of the palette group. The palette has a glass colour when its
record has a ``glass`` field. Stub suite (no Blender), with the helpers of
``test_translated.py``.
"""

from __future__ import annotations

import types
import unittest

import shader_graph_samples as samples
import test_translated as base

planning = base.planning
shader_graph = base.shader_graph
translated = base.translated

GLASS_ENTRY = {"name": "Palette Entry 1 Glass", "class": "palette_entry", "type": "vector", "entry": 1, "part": "glass"}


def glass_graph() -> dict:
    ops = [{"id": "n1", "op": "scale", "args": [{"input": GLASS_ENTRY["name"]}, 0.5]}]
    return samples.document("glass", [GLASS_ENTRY], ops, {"albedo": {"op": "n1"}})


def palette_with(**extra) -> types.SimpleNamespace:
    return types.SimpleNamespace(**{**vars(types.SimpleNamespace(id="palette/test", raw={}, **base.DECALS)), **extra})


class GlassReaderTests(unittest.TestCase):
    def test_the_reader_accepts_a_glass_part(self) -> None:
        graph = shader_graph.parse_graph(glass_graph())
        self.assertEqual([(i.entry, i.part, i.value_type) for i in graph.inputs], [(1, "glass", "vector")])

    def test_a_glass_part_with_the_type_float_is_refused(self) -> None:
        document = samples.document("glass-float", [{**GLASS_ENTRY, "type": "float"}], [], {})
        with self.assertRaises(shader_graph.GraphError) as raised:
            shader_graph.parse_graph(document)
        self.assertEqual(raised.exception.code, "type_mismatch")


class GlassBindingTests(unittest.TestCase):
    def test_the_glass_part_reads_the_glass_colour_output(self) -> None:
        self.assertEqual(planning.palette_output(1, "glass"), "Glass Color")

    def test_the_palette_has_glass_only_when_the_record_has_a_glass_colour(self) -> None:
        with_glass = translated._palette_parts(palette_with(raw={"glass": [0.1, 0.2, 0.3]}))
        self.assertEqual(with_glass[planning.PALETTE_WHOLE], {"glass"})
        self.assertNotIn(planning.PALETTE_WHOLE, translated._palette_parts(palette_with(raw={})))

    def test_a_palette_with_no_glass_colour_refuses_the_material(self) -> None:
        graph = shader_graph.parse_graph(glass_graph())
        binding = planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": "glass"}})
        parts = {"primary": {"diffuse"}, "secondary": {"diffuse"}, "tertiary": {"diffuse"}}
        with self.assertRaises(planning.TranslationRefused) as caught:
            planning.check_binding(graph, binding, parts)
        self.assertEqual(caught.exception.reason, "the palette has no glass colour: the package needs a new export")
        with self.assertRaises(planning.TranslationRefused) as caught:
            planning.check_binding(graph, binding, None)
        self.assertEqual(caught.exception.reason, "the shader reads the palette and the material has no palette")
        parts[planning.PALETTE_WHOLE] = {"glass"}
        planning.check_binding(graph, binding, parts)


class GlassMaterialTests(base.TranslatedCase):
    def test_the_glass_part_is_a_link_from_the_glass_output_of_the_palette_group(self) -> None:
        palette = palette_with(raw=self.palette.raw | {"glass": [0.5, 0.6, 0.7]})
        material, built = self.build(base.Importer(self.root), self.record(glass_graph()), palette=palette)
        self.assertTrue(built)
        stage = material.node_tree.nodes
        node = next(n for n in stage if getattr(n.node_tree, "name", "").startswith("SB Synthetic glass"))
        source = node.inputs["Palette Entry 1 Glass"].links[0].from_socket
        self.assertEqual((source.node.node_tree.name, source.name), ("StarBreaker Palette test", "Glass Color"))

    def test_a_palette_with_no_glass_colour_builds_the_hand_port(self) -> None:
        importer = base.Importer(self.root)
        _, built = self.build(importer, self.record(glass_graph()), "plain", palette=self.palette)
        self.assertFalse(built)
        reasons = {e["material"]: e["reason"] for e in importer.publish_translation_report()["fallbacks"]}
        self.assertEqual(reasons["plain"], "the palette has no glass colour: the package needs a new export")


if __name__ == "__main__":
    unittest.main()
