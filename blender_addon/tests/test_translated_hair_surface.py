"""``SB To Principled Hair``: the values of the game's hair G-buffer (WOR-2101).

``HairPBR`` ``ZPassPS`` stores ``Reflectance = reflectance * 0.5`` and ``Smoothness =
roughness`` for the lighting model ``LIGHTINGMODEL_HAIR``; ``DeferredShadingHairCS``
reads them back as the roughness and the weight (``x * 2``) of the hair reflection lobe,
whose Fresnel has F0 0.045 (``Hair_F``). Read as a standard surface, the hair was a
near mirror (F0 up to 0.7) and rendered white.
"""

from __future__ import annotations

import math
import unittest

import test_translated as base


def _f0_of_ior(ior: float) -> float:
    return ((ior - 1.0) / (ior + 1.0)) ** 2


class HairSurfaceGroupTests(unittest.TestCase):
    def setUp(self) -> None:
        base.fake_nodes.install(self)
        from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group

        self.tree = ensure_to_principled_group("hair")
        self.node = base.fake_nodes.Nodes(base.fake_nodes.Tree("outer")).new("ShaderNodeGroup")
        self.node.node_tree = self.tree
        self.principled = next(n for n in self.tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")

    def value(self, name: str):
        link = self.principled.inputs[name].links[0]
        return base.fake_nodes.evaluate(link.from_socket, base.fake_nodes.FakeContext(), (self.node, None))

    def set_inputs(self, **values) -> None:
        for name, value in values.items():
            self.node.inputs[base.TO_PRINCIPLED_INPUTS[name]].default_value = value

    def test_the_smoothness_output_of_hair_is_the_roughness(self) -> None:
        self.set_inputs(smoothness=0.564, reflectance=(0.3, 0.3, 0.3))
        self.assertAlmostEqual(self.value("Roughness"), 0.564, places=5)

    def test_the_reflectance_is_half_the_lobe_weight_with_the_hair_fresnel(self) -> None:
        for stored in (0.5, 0.25, 0.1):
            with self.subTest(stored=stored):
                self.set_inputs(smoothness=0.5, reflectance=(stored, stored, stored))
                self.assertAlmostEqual(_f0_of_ior(self.value("IOR")), 0.045 * 2.0 * stored, places=5)

    def test_the_hair_reflection_is_not_tinted(self) -> None:
        self.set_inputs(smoothness=0.5, reflectance=(0.4, 0.4, 0.4))
        for got in self.value("Specular Tint"):
            self.assertTrue(math.isclose(got, 1.0, rel_tol=1e-5), got)

    def test_a_standard_surface_keeps_its_reading(self) -> None:
        from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group

        tree = ensure_to_principled_group("standard")
        node = base.fake_nodes.Nodes(base.fake_nodes.Tree("outer2")).new("ShaderNodeGroup")
        node.node_tree = tree
        node.inputs[base.TO_PRINCIPLED_INPUTS["smoothness"]].default_value = 0.75
        node.inputs[base.TO_PRINCIPLED_INPUTS["reflectance"]].default_value = (0.04, 0.04, 0.04)
        principled = next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled")

        def value(name):
            link = principled.inputs[name].links[0]
            return base.fake_nodes.evaluate(link.from_socket, base.fake_nodes.FakeContext(), (node, None))

        self.assertAlmostEqual(value("Roughness"), 0.25)
        self.assertAlmostEqual(_f0_of_ior(value("IOR")), 0.04, places=5)


if __name__ == "__main__":
    unittest.main()
