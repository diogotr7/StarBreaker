"""Translated shaders: the palette part ``glass`` (contract version 5) and the
lighting type ``glass`` (its ``refraction`` output: contract version 11).

A ``palette_entry`` input with part ``glass`` is the glass colour of the tint
palette, one per palette (entry 1). The material links it from the output
``Glass Color`` of the palette group. The palette has a glass colour when its
record has a ``glass`` field. Stub suite (no Blender), with the helpers of
``test_translated.py``.
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import types
import unittest
from pathlib import Path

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


GLASS_VALUES = {"specular_weight": [1.5, 1.0, 0.5], "transmission": [0.2, 0.3, 0.4], "emission": [0.0, 0.1, 0.0]}


def lit_glass_graph(key: str = "lit-glass", **outputs) -> dict:
    document = samples.document(key, [], [], {**GLASS_VALUES, **outputs})
    document["outputs"]["lighting_type"] = "glass"
    return document


class GlassLightingTypeTests(unittest.TestCase):
    def test_a_glass_graph_with_its_outputs_is_accepted(self) -> None:
        graph = shader_graph.parse_graph(lit_glass_graph())
        planning.check_binding(graph, planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": "lit-glass"}}), None)

    def test_a_glass_graph_needs_the_transmission_and_the_specular_weight(self) -> None:
        for missing in ("transmission", "specular_weight"):
            with self.subTest(missing=missing):
                document = lit_glass_graph()
                del document["outputs"][missing]
                graph = shader_graph.parse_graph(document)
                binding = planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": "lit-glass"}})
                with self.assertRaises(planning.TranslationRefused) as caught:
                    planning.check_binding(graph, binding, None)
                self.assertEqual(caught.exception.reason, f"lighting type `glass` needs the output `{missing}`")

    def test_a_glass_graph_can_have_a_refraction_and_needs_none(self) -> None:
        graph = shader_graph.parse_graph(lit_glass_graph(refraction=[0.25, 0.25, 0.125]))
        self.assertIn("refraction", graph.outputs)
        self.assertNotIn("refraction", planning.REQUIRED_OUTPUTS["glass"])

    def test_a_refraction_on_another_lighting_type_is_refused(self) -> None:
        document = lit_glass_graph(refraction=[0.25, 0.25, 0.125])
        document["outputs"]["lighting_type"] = "standard"
        with self.assertRaises(shader_graph.GraphError) as raised:
            shader_graph.parse_graph(document)
        self.assertEqual(raised.exception.code, "malformed")


class GlassGroupTests(unittest.TestCase):
    def setUp(self) -> None:
        base.fake_nodes.install(self)
        from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group

        self.tree = ensure_to_principled_group("glass")
        self.node = base.fake_nodes.Nodes(base.fake_nodes.Tree("outer")).new("ShaderNodeGroup")
        self.node.node_tree = self.tree

    def one(self, kind: str):
        found = [n for n in self.tree.nodes if n.bl_idname == kind]
        self.assertEqual(len(found), 1, kind)
        return found[0]

    def value(self, socket, context=None):
        link = socket.links[0]
        return base.fake_nodes.evaluate(link.from_socket, context or base.fake_nodes.FakeContext(), (self.node, None))

    def set_inputs(self, **values) -> None:
        for name, value in values.items():
            self.node.inputs[base.TO_PRINCIPLED_INPUTS[name]].default_value = value

    def test_the_new_inputs_have_readable_names(self) -> None:
        names = [i.name for i in self.tree.interface.items("INPUT")]
        self.assertIn("Specular Weight", names)
        self.assertIn("Transmission", names)
        self.assertIn("Refraction", names)

    def test_a_graph_with_no_refraction_refracts_nothing(self) -> None:
        item = next(i for i in self.tree.interface.items("INPUT") if i.name == "Refraction")
        self.assertEqual(tuple(item.default_value), (0.0, 0.0, 0.0))

    def test_a_camera_ray_and_a_view_through_glass_see_the_glass_and_every_ray_sees_its_emission(self) -> None:
        output = self.one("NodeGroupOutput")
        top = output.inputs["Shader"].links[0].from_node
        self.assertEqual(top.bl_idname, "ShaderNodeAddShader")
        sources = {l.from_node.bl_idname: l.from_node for l in top.inputs[0].links + top.inputs[1].links}
        self.assertEqual(set(sources), {"ShaderNodeMixShader", "ShaderNodeEmission"})
        mix = sources["ShaderNodeMixShader"]
        # Glass behind a refracting pane keeps its tint: the engine's refraction reads a back buffer
        # that already holds the glass drawn behind it (WOR-2420). A shadow or a bounce passes clear.
        for ray, expected in (("camera", 1.0), ("transmission", 1.0), ("shadow", 0.0), ("diffuse", 0.0)):
            context = base.fake_nodes.FakeContext(ray=ray)
            self.assertEqual(self.value(mix.inputs[0], context), expected, ray)
        clear = mix.inputs[1].links[0].from_node
        self.assertEqual(clear.bl_idname, "ShaderNodeBsdfTransparent")
        self.assertEqual(tuple(clear.inputs["Color"].default_value), (1.0, 1.0, 1.0, 1.0))
        seen, todo = set(), [mix.inputs[2].links[0].from_node]
        while todo:
            node = todo.pop()
            if node.bl_idname == "ShaderNodeAddShader":
                todo.extend(l.from_node for l in node.inputs[0].links + node.inputs[1].links)
            else:
                seen.add(node.bl_idname)
        # The blend share is a Transparent BSDF; the reads of the picture behind are a Refraction BSDF.
        self.assertEqual(seen, {"ShaderNodeBsdfDiffuse", "ShaderNodeBsdfAnisotropic", "ShaderNodeBsdfTransparent", "ShaderNodeBsdfRefraction"})
        self.assertEqual(self.one("ShaderNodeEmission").inputs["Strength"].default_value, 1.0)
        self.assertNotIn("ShaderNodeBsdfPrincipled", [n.bl_idname for n in self.tree.nodes])

    def test_the_closure_colours_of_a_pixel(self) -> None:
        self.set_inputs(
            albedo=(0.1, 0.2, 0.3), smoothness=0.75, reflectance=(0.04, 0.04, 0.04),
            specular_weight=(1.5, 1.0, 0.5), transmission=(0.2, 0.3, 0.4), refraction=(0.05, 0.06, 0.07),
            emission=(0.0, 0.1, 0.0), normal=(0.0, 0.0, 1.0),
        )
        diffuse, glossy = self.one("ShaderNodeBsdfDiffuse"), self.one("ShaderNodeBsdfAnisotropic")
        refraction, emission = self.one("ShaderNodeBsdfRefraction"), self.one("ShaderNodeEmission")
        through = [n for n in self.tree.nodes if n.bl_idname == "ShaderNodeBsdfTransparent" and n.inputs["Color"].links]
        self.assertEqual(len(through), 1)
        self.assertEqual(self.value(diffuse.inputs["Color"]), (0.1, 0.2, 0.3))
        self.assertEqual(self.value(through[0].inputs["Color"]), (0.2, 0.3, 0.4))
        self.assertEqual(self.value(refraction.inputs["Color"]), (0.05, 0.06, 0.07))
        self.assertEqual(self.value(emission.inputs["Color"]), (0.0, 0.1, 0.0))
        self.assertAlmostEqual(self.value(glossy.inputs["Roughness"]), 0.25)
        # The picture behind is a sharp read at a small offset, never a lobe of the smoothness:
        # a cap with smoothness 0 (no specular) must not scatter the view (WOR-2046).
        self.assertFalse(refraction.inputs["Roughness"].links)
        self.assertEqual(refraction.inputs["Roughness"].default_value, 0.0)
        # And it leaves the pane in the direction it came (a flat slab): any other index of
        # refraction moves the cockpit behind a canopy (WOR-3473).
        self.assertEqual(refraction.inputs["IOR"].default_value, 1.0)
        # Schlick: F0 + (1 - F0) (1 - |N.V|)^5, N.V = 0.8 in the fake context, times the weight.
        fresnel = 0.04 + 0.96 * 0.2**5
        for normal in ((0.0, 0.0, 1.0), (0.0, 0.0, -1.0)):
            with self.subTest(normal=normal):
                self.set_inputs(normal=normal)
                colour = self.value(glossy.inputs["Color"])
                for got, weight in zip(colour, (1.5, 1.0, 0.5)):
                    self.assertAlmostEqual(got, fresnel * weight)
        self.set_inputs(normal=(0.0, 1.0, 0.0))  # N.V = 0.6
        self.assertAlmostEqual(self.value(glossy.inputs["Color"])[1], 0.04 + 0.96 * 0.4**5)


class GlassLitMaterialTests(base.TranslatedCase):
    def test_a_glass_graph_builds_with_the_glass_group(self) -> None:
        material, built = self.build(base.Importer(self.root), self.record(lit_glass_graph()))
        self.assertTrue(built)
        output = next(n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial")
        self.assertEqual(output.inputs[0].links[0].from_socket.node.node_tree.name, "SB To Principled Glass")

    def test_the_refraction_output_goes_to_the_refraction_input(self) -> None:
        material, built = self.build(base.Importer(self.root), self.record(lit_glass_graph("lit-glass-refraction", refraction=[0.25, 0.25, 0.125])))
        self.assertTrue(built)
        group = next(n for n in material.node_tree.nodes if getattr(n.node_tree, "name", "") == "SB To Principled Glass")
        # Constant outputs are the values of the group's inputs.
        self.assertEqual(tuple(group.inputs["Refraction"].default_value), (0.25, 0.25, 0.125))
        self.assertEqual(tuple(group.inputs["Transmission"].default_value), (0.2, 0.3, 0.4))

    def test_a_decal_on_translated_glass_has_no_host_colour(self) -> None:
        # Parity: the hand port's glass (group SB_GlassPBR_v1) gives a decal no host colour.
        from starbreaker_addon.runtime.importer.builders import BuildersMixin

        document = glass_graph()
        document["outputs"] = {**lit_glass_graph()["outputs"], "transmission": {"op": "n1"}}
        palette = palette_with(raw=self.palette.raw | {"glass": [0.5, 0.6, 0.7]})
        material, built = self.build(base.Importer(self.root), self.record(document), palette=palette)
        self.assertTrue(built)
        self.assertIsNone(BuildersMixin._host_material_color_socket(material))
        self.assertEqual(BuildersMixin._host_material_color_target(material), (None, None))

    def test_other_translated_groups_give_the_albedo_as_host_colour(self) -> None:
        from starbreaker_addon.runtime.importer.builders import BuildersMixin

        self.assertEqual(BuildersMixin._translated_host_color_input("SB To Principled Standard"), "Albedo")
        self.assertIsNone(BuildersMixin._translated_host_color_input("SB To Principled Glass"))


PROBE = Path(__file__).resolve().parent / "translated_glass_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class GlassBlenderTests(unittest.TestCase):
    """The glass group in Cycles gives the picture of the game's forward pass."""

    def test_the_rendered_pane_has_the_colour_of_the_forward_pass(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", str(result)],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        world = report["world"]
        want = {
            "transmission": [w * t for w, t in zip(world, (0.5, 0.25, 1.0))],
            "refraction": [w * t for w, t in zip(world, (0.5, 0.25, 1.0))],
            "emission": [0.1, 0.2, 0.3],
            "specular": [0.04 * w for w in world],  # F0 at normal incidence, the world reflected
            "stacked": [0.25 * w for w in world],  # blend shares compound, as the engine's blends do
            # A refracted view keeps the tint of the pane behind (WOR-2420).
            "stacked_refraction": [0.25 * w for w in world],
        }
        for name, colour in want.items():
            with self.subTest(case=name):
                for got, expected in zip(report["rows"][name], colour):
                    self.assertAlmostEqual(got, expected, delta=0.005, msg=f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
