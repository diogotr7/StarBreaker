"""``emission_gate.sync_emission_sampling``: which gated glow is a Cycles mesh light (WOR-2041, WOR-2459).

Game match: no gated glow is sampled as a light. Realistic: a glow of one colour is (``AUTO``); a
glow whose colour comes from a texture is not (``NONE``): Cycles picks a point of a mesh light by
area, not by texel, so a texture-masked glow spent its light samples on dark texels (Clipper
cockpit panels: noise 0.95 -> 0.55 of the panel mean, the same mean).
"""

from __future__ import annotations

import types
import unittest

import fake_nodes


class EmissionSamplingTests(unittest.TestCase):
    def setUp(self) -> None:
        fake_nodes.install(self)
        from starbreaker_addon.runtime.importer.emission_gate import sync_emission_sampling

        self.sync = sync_emission_sampling

    def material(self, name: str) -> fake_nodes.Material:
        material = fake_nodes.Material(name)
        material.cycles = types.SimpleNamespace(emission_sampling="AUTO")
        return material

    def lighting_group(self) -> fake_nodes.Tree:
        """A group that gates its ``Emission`` input, as the exporter's print groups do."""
        tree = fake_nodes.Tree("SB To Principled")
        tree.interface.new_socket("Emission", in_out="INPUT", socket_type="NodeSocketVector")
        gated = tree.nodes.new("ShaderNodeVectorMath")
        gated.operation, gated.label = "SCALE", "Emission Gated"
        tree.links.new(tree.nodes.new("NodeGroupInput").outputs["Emission"], gated.inputs[0])
        tree.links.new(fake_nodes.emission_gate(tree.nodes, tree.links), gated.inputs[3])
        return tree

    def translated(self, name: str, textured: bool) -> fake_nodes.Material:
        """A translated material: the group of its shader type, its glow from a texture or a constant."""
        material = self.material(name)
        nodes, links = material.node_tree.nodes, material.node_tree.links
        group = nodes.new("ShaderNodeGroup")
        group.node_tree = self.lighting_group()
        emission = group.inputs["Emission"]
        if textured:
            mask = nodes.new("ShaderNodeMath")
            mask.operation = "MULTIPLY"
            links.new(nodes.new("ShaderNodeTexImage").outputs["Alpha"], mask.inputs[0])
            links.new(mask.outputs[0], emission)  # through a node, not straight from the texture
        else:
            emission.default_value = (0.2, 0.6, 1.0)
        return material

    def built(self, name: str, textured: bool) -> fake_nodes.Material:
        """A hand-made material: its ``Emission Gated`` node in the material tree."""
        material = self.material(name)
        nodes, links = material.node_tree.nodes, material.node_tree.links
        gated = nodes.new("ShaderNodeVectorMath")
        gated.operation, gated.label = "SCALE", "Emission Gated"
        source = nodes.new("ShaderNodeTexImage" if textured else "ShaderNodeRGB")
        links.new(source.outputs["Color"], gated.inputs[0])
        links.new(fake_nodes.emission_gate(nodes, links), gated.inputs[3])
        links.new(gated.outputs[0], nodes.new("ShaderNodeBsdfPrincipled").inputs["Emission Color"])
        return material

    def test_realistic_samples_only_a_glow_of_one_colour(self) -> None:
        materials = [self.translated("t_tex", True), self.translated("t_const", False),
                     self.built("b_tex", True), self.built("b_const", False)]
        self.assertEqual(self.sync(materials, False), 4)
        self.assertEqual({m.name: m.cycles.emission_sampling for m in materials},
                         {"t_tex": "NONE", "t_const": "AUTO", "b_tex": "NONE", "b_const": "AUTO"})

    def test_game_match_samples_no_gated_glow(self) -> None:
        materials = [self.translated("t_tex", True), self.translated("t_const", False), self.built("b_const", False)]
        self.sync(materials, True)
        self.assertEqual({m.cycles.emission_sampling for m in materials}, {"NONE"})

    def test_ungated_material_is_left_alone(self) -> None:
        material = self.material("plain")
        material.cycles.emission_sampling = "FRONT"
        self.assertEqual(self.sync([material], False), 0)
        self.assertEqual(material.cycles.emission_sampling, "FRONT")


if __name__ == "__main__":
    unittest.main()
