"""Translated shaders: lighting type ``hair_lobes`` (contract version 9).

An opt-in compatibility graph for the old ``Hair`` family's cap pass, not a
compiled translation. ``SB To Principled Hair_Lobes``: a Diffuse BSDF, two Hair
BSDF reflection lobes, an Emission shader and a Transparent BSDF for the light
from behind. Stub suite (no Blender), with the helpers of ``test_translated.py``;
the Blender test runs ``translated_hair_lobes_blender_probe.py``.
"""

from __future__ import annotations

import copy
import json
import math
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

import test_translated as base

planning = base.planning
shader_graph = base.shader_graph

FIXTURE = base.FIXTURES / "valid" / "hair_lobes.json"
HAIR_OUTPUTS = (
    "hair_tangent", "hair_exponent", "hair_colour",
    "hair_tangent_secondary", "hair_exponent_secondary", "hair_colour_secondary",
)
COMPAT_CLASS = "compatibility: old Hair two-lobe, Blender hair lobes for Kajiya-Kay"


def fixture() -> dict:
    return json.loads(FIXTURE.read_text(encoding="utf-8"))


def binding(key: str = "hair_lobes") -> planning.MaterialBinding:
    return planning.material_binding({planning.SIDECAR_FIELD: {"variant_key": key}})


class HairLobesPlanTests(unittest.TestCase):
    def test_the_plan_accepts_the_fixture(self) -> None:
        graph = shader_graph.parse_graph(fixture())
        self.assertIn("hair_lobes", planning.SUPPORTED_LIGHTING_TYPES)
        planning.check_binding(graph, binding(), None)
        self.assertEqual(set(planning.plan_graph(graph).outputs), {"albedo", "normal", "emission", "transmission", *HAIR_OUTPUTS})

    def test_the_six_hair_outputs_are_required(self) -> None:
        required = planning.REQUIRED_OUTPUTS["hair_lobes"]
        for name in ("albedo", "normal", "transmission", *HAIR_OUTPUTS):
            self.assertIn(name, required)

    def test_a_graph_missing_a_hair_output_is_refused(self) -> None:
        for missing in HAIR_OUTPUTS:
            with self.subTest(missing=missing):
                document = fixture()
                del document["outputs"][missing]
                graph = shader_graph.parse_graph(document)
                with self.assertRaises(planning.TranslationRefused) as caught:
                    planning.check_binding(graph, binding(), None)
                self.assertEqual(caught.exception.reason, f"lighting type `hair_lobes` needs the output `{missing}`")


class HairLobesGroupTests(unittest.TestCase):
    def setUp(self) -> None:
        base.fake_nodes.install(self)
        from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group

        self.tree = ensure_to_principled_group("hair_lobes")
        self.node = base.fake_nodes.Nodes(base.fake_nodes.Tree("outer")).new("ShaderNodeGroup")
        self.node.node_tree = self.tree
        outputs = fixture()["outputs"]
        for name in ("albedo", "normal", "emission", "transmission", *HAIR_OUTPUTS):
            self.node.inputs[base.TO_PRINCIPLED_INPUTS[name]].default_value = outputs[name]

    def of_kind(self, kind: str) -> list:
        return [n for n in self.tree.nodes if n.bl_idname == kind]

    def source(self, socket):
        return socket.links[0].from_socket

    def value(self, socket):
        return base.fake_nodes.evaluate(self.source(socket), base.fake_nodes.FakeContext(), (self.node, None))

    def group_input(self, socket) -> str:
        source = self.source(socket)
        self.assertEqual(source.node.bl_idname, "NodeGroupInput")
        return source.name

    def test_two_hair_reflection_lobes(self) -> None:
        lobes = self.of_kind("ShaderNodeBsdfHair")
        self.assertEqual(len(lobes), 2)
        wired = {}
        for lobe in lobes:
            self.assertEqual(lobe.component, "Reflection")
            self.assertEqual(lobe.inputs["Offset"].default_value, 0.0)
            self.assertFalse(lobe.inputs["Offset"].links)
            self.assertEqual(lobe.inputs["RoughnessV"].default_value, 1.0)
            self.assertFalse(lobe.inputs["RoughnessV"].links)
            wired[self.group_input(lobe.inputs["Tangent"])] = lobe
        self.assertEqual(set(wired), {"Hair Tangent", "Hair Tangent Secondary"})
        for suffix, exponent in (("", 64.0), (" Secondary", 16.0)):
            lobe = wired["Hair Tangent" + suffix]
            self.assertEqual(self.group_input(lobe.inputs["Color"]), "Hair Colour" + suffix)
            self.assertAlmostEqual(self.value(lobe.inputs["RoughnessU"]), math.sqrt(2.0 / (exponent + 2.0)))

    def test_diffuse_emission_and_the_light_from_behind(self) -> None:
        (diffuse,) = self.of_kind("ShaderNodeBsdfDiffuse")
        self.assertEqual(self.group_input(diffuse.inputs["Color"]), "Albedo")
        self.assertEqual(self.group_input(diffuse.inputs["Normal"]), "Normal")
        (emission,) = self.of_kind("ShaderNodeEmission")
        gated = self.source(emission.inputs["Color"]).node  # the emission gate (WOR-1973)
        self.assertEqual(gated.label, "Emission Gated")
        self.assertEqual(self.group_input(gated.inputs[0]), "Emission")
        self.assertEqual(emission.inputs["Strength"].default_value, 1.0)
        behind = [n for n in self.of_kind("ShaderNodeBsdfTransparent") if n.inputs["Color"].links]
        self.assertEqual(len(behind), 1)
        self.assertEqual(self.group_input(behind[0].inputs["Color"]), "Transmission")
        self.assertEqual(self.of_kind("ShaderNodeBsdfPrincipled"), [])

    def test_the_closures_are_summed_and_a_discarded_pixel_is_clear(self) -> None:
        (output,) = self.of_kind("NodeGroupOutput")
        mix = self.source(output.inputs["Shader"]).node
        self.assertEqual(mix.bl_idname, "ShaderNodeMixShader")
        self.assertEqual(self.group_input(mix.inputs[0]), "Discard")
        clear = self.source(mix.inputs[2]).node
        self.assertEqual(clear.bl_idname, "ShaderNodeBsdfTransparent")
        self.assertEqual(tuple(clear.inputs["Color"].default_value), (1.0, 1.0, 1.0, 1.0))
        seen, todo = [], [self.source(mix.inputs[1]).node]
        while todo:
            node = todo.pop()
            if node.bl_idname == "ShaderNodeAddShader":
                todo.extend(self.source(socket).node for socket in node.inputs)
            else:
                seen.append(node.bl_idname)
        self.assertEqual(sorted(seen), sorted([
            "ShaderNodeBsdfDiffuse", "ShaderNodeBsdfHair", "ShaderNodeBsdfHair", "ShaderNodeEmission", "ShaderNodeBsdfTransparent",
        ]))


class HairLobesMaterialTests(base.TranslatedCase):
    def test_the_material_is_labelled_a_compatibility_graph(self) -> None:
        material, built = self.build(base.Importer(self.root), self.record(fixture()))
        self.assertTrue(built)
        self.assertEqual(material[base.translated.PROP_TRANSLATED_CLASS], COMPAT_CLASS)
        output = next(n for n in material.node_tree.nodes if n.bl_idname == "ShaderNodeOutputMaterial")
        lighting = output.inputs[0].links[0].from_socket.node
        self.assertEqual(lighting.node_tree.name, "SB To Principled Hair_Lobes")
        self.assertEqual(lighting.label, planning.COMPAT_NODE_LABEL)
        self.assertLessEqual(len(lighting.label), 63)  # Blender cuts a longer label

    def test_a_compiled_translation_has_no_compatibility_label(self) -> None:
        material = base.fake_nodes.Material("material")
        material[base.translated.PROP_TRANSLATED_CLASS] = COMPAT_CLASS  # an earlier build of the same material
        importer = base.Importer(self.root)
        self.assertTrue(importer._build_translated_material(material, self.record(base.samples.constants()), None, base.plan_for()))
        self.assertNotIn(base.translated.PROP_TRANSLATED_CLASS, material)

    def test_a_graph_missing_a_hair_output_builds_the_hand_port(self) -> None:
        document = copy.deepcopy(fixture())
        del document["outputs"]["hair_exponent_secondary"]
        importer = base.Importer(self.root)
        _, built = self.build(importer, self.record(document), "hair")
        self.assertFalse(built)
        reasons = {e["material"]: e["reason"] for e in importer.publish_translation_report()["fallbacks"]}
        self.assertEqual(reasons["hair"], "lighting type `hair_lobes` needs the output `hair_exponent_secondary`")


PROBE = Path(__file__).resolve().parent / "translated_hair_lobes_blender_probe.py"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class HairLobesBlenderTests(unittest.TestCase):
    """The import, two refreshes, and a save and reopen keep one ``hair_lobes`` node tree."""

    def test_the_hair_lobes_material_through_import_refresh_and_reopen(self) -> None:
        with tempfile.TemporaryDirectory() as directory:
            result = Path(directory) / "result.json"
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--python-exit-code", "1", "--python", str(PROBE), "--", directory],
                capture_output=True, text=True, timeout=600,
            )
            self.assertTrue(result.is_file(), run.stdout[-3000:] + run.stderr[-3000:])
            report = json.loads(result.read_text(encoding="utf-8"))
        stages = report["stages"]
        self.assertEqual([s["stage"] for s in stages], ["import", "refresh 1", "refresh 2", "reopen", "reopen refresh"])
        for stage in stages:
            with self.subTest(stage=stage["stage"]):
                self.assertEqual(stage["structure"], stages[0]["structure"])
                self.assertEqual(stage["material_nodes"], stages[0]["material_nodes"])
                self.assertEqual(stage["label"], planning.COMPAT_NODE_LABEL)
                self.assertEqual(stage["materials"], 1)
                self.assertEqual(stage["lighting_groups"], 1)
                self.assertEqual(stage["provenance"], COMPAT_CLASS)
        structure = stages[0]["structure"]
        lobes = sorted(structure["lobes"], key=lambda lobe: lobe["tangent"])
        self.assertEqual([lobe["tangent"] for lobe in lobes], ["Hair Tangent", "Hair Tangent Secondary"])
        for lobe, exponent in zip(lobes, (64.0, 16.0)):
            self.assertEqual(lobe["component"], "Reflection")
            self.assertEqual((lobe["offset"], lobe["roughness_v"]), (0.0, 1.0))
            self.assertEqual(lobe["roughness_u_chain"], ["SQRT", "DIVIDE", "ADD"])
            self.assertEqual(lobe["exponent"], lobe["tangent"].replace("Tangent", "Exponent"))
            self.assertEqual(lobe["colour"], lobe["tangent"].replace("Tangent", "Colour"))
        self.assertEqual(structure["diffuse"], {"Color": "Albedo", "Normal": "Normal"})
        self.assertEqual(structure["behind"], "Transmission")
        self.assertEqual(structure["emission"], {"gate": "Emission Gated", "source": "Emission"})
        self.assertEqual(structure["nodes"].count("ShaderNodeBsdfHair"), 2)
        # Blender's value of each lobe's longitudinal roughness, rendered in one Cycles pixel,
        # for the fixture's exponents (64, primary; 16, secondary).
        self.assertEqual(report["exponents"], [64.0, 16.0])
        for exponent, got in zip(report["exponents"], report["roughness_u"]):
            self.assertAlmostEqual(got, math.sqrt(2.0 / (exponent + 2.0)), places=4, msg=f"Blender {report['blender']}")


if __name__ == "__main__":
    unittest.main()
