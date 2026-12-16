"""``SB To Principled``: in Game match the specular is added to the diffuse, not layered over it (WOR-2092).

The engine lights the diffuse with ``DiffuseLambert(NdotL) = NdotL`` and adds the specular
(``diffuse * Albedo + specular``): no Fresnel term takes light from the diffuse. Cycles'
Principled BSDF puts its dielectric specular as a layer over the diffuse and dims the diffuse by
the layer's albedo, more at glancing views (400i white paint: diffuse colour 0.68 face-on, 0.50
where the glossy colour is above 0.2; the game's albedo is a flat 0.672). In Game match the main
Principled has no dielectric specular (Specular IOR Level 0) and no coat, and a second Principled with
a black base gives the same specular lobe and coat, added with the opacity as its weight. Realistic
keeps the layers.
"""

from __future__ import annotations

import unittest

import test_translated as base

#: Blender's neutral Specular IOR Level: the specular of the IOR as it is.
NEUTRAL_SPECULAR = 0.5
LIT_TYPES = ("standard", "hair", "skin", "eye", "cloth", "clear_coat")


class DiffuseLayerTests(unittest.TestCase):
    def setUp(self) -> None:
        base.fake_nodes.install(self)
        from starbreaker_addon.runtime.constants import SCENE_GAME_MATCH_FLAG_PROP
        from starbreaker_addon.runtime.importer.to_principled import ensure_to_principled_group

        self.flag_name = SCENE_GAME_MATCH_FLAG_PROP
        self.ensure = ensure_to_principled_group

    def group(self, lighting_type: str):
        tree = self.ensure(lighting_type)
        node = base.fake_nodes.Nodes(base.fake_nodes.Tree(f"outer-{lighting_type}")).new("ShaderNodeGroup")
        node.node_tree = tree
        output = next(n for n in tree.nodes if n.bl_idname == "NodeGroupOutput")
        return tree, node, output.inputs["Shader"].links[0].from_node

    def value(self, socket, node, game_match: bool):
        context = base.fake_nodes.FakeContext(scene={self.flag_name: 1.0 if game_match else 0.0})
        if not socket.links:
            return socket.default_value
        return base.fake_nodes.evaluate(socket.links[0].from_socket, context, (node, None))

    def parts(self, lighting_type: str):
        tree, node, top = self.group(lighting_type)
        self.assertEqual(top.bl_idname, "ShaderNodeAddShader")
        main = top.inputs[0].links[0].from_node
        mix = top.inputs[1].links[0].from_node
        self.assertEqual((main.bl_idname, mix.bl_idname), ("ShaderNodeBsdfPrincipled", "ShaderNodeMixShader"))
        self.assertEqual(mix.inputs[1].links, [], "Realistic side of the mix: no closure")
        lobe = mix.inputs[2].links[0].from_node
        self.assertEqual(lobe.bl_idname, "ShaderNodeBsdfPrincipled")
        # The main Principled is the first one, so readers that take the first find it.
        self.assertIs(next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled"), main)
        return node, main, mix, lobe

    def test_game_match_takes_the_specular_layer_off_the_diffuse(self) -> None:
        for lighting_type in LIT_TYPES:
            with self.subTest(lighting_type=lighting_type):
                node, main, _, _ = self.parts(lighting_type)
                level = main.inputs["Specular IOR Level"]
                self.assertEqual(self.value(level, node, game_match=False), NEUTRAL_SPECULAR)
                self.assertEqual(self.value(level, node, game_match=True), 0.0)

    def test_the_added_lobe_is_the_same_specular_on_black(self) -> None:
        for lighting_type in LIT_TYPES:
            with self.subTest(lighting_type=lighting_type):
                node, main, _, lobe = self.parts(lighting_type)
                self.assertEqual(tuple(lobe.inputs["Base Color"].default_value[:3]), (0.0, 0.0, 0.0))
                self.assertEqual(lobe.inputs["Base Color"].links, [])
                self.assertEqual(lobe.inputs["Specular IOR Level"].default_value, NEUTRAL_SPECULAR)
                self.assertEqual(lobe.inputs["Specular IOR Level"].links, [])
                for name in ("Roughness", "IOR", "Specular Tint", "Normal"):
                    self.assertIs(lobe.inputs[name].links[0].from_socket, main.inputs[name].links[0].from_socket, name)
                # Its weight is the opacity (the mix factor), so it has no alpha or glow of its own.
                for name in ("Alpha", "Emission Color", "Sheen Weight"):
                    self.assertEqual(lobe.inputs[name].links, [], name)

    def test_game_match_moves_the_coat_off_the_diffuse_onto_the_added_lobe(self) -> None:
        # The engine's coat adds a reflection (ShadeLib SpecularGGX: + clearCoat * ccD * ccG * ccF) and
        # lerps only the specular to the coat's probe reflection (MergedTiledShading): it never dims the diffuse.
        from starbreaker_addon.runtime.constants import TO_PRINCIPLED_COAT_IOR, TO_PRINCIPLED_COAT_ROUGHNESS

        for lighting_type in LIT_TYPES:
            with self.subTest(lighting_type=lighting_type):
                node, main, _, lobe = self.parts(lighting_type)
                node.inputs[base.TO_PRINCIPLED_INPUTS["coat"]].default_value = 0.8
                self.assertAlmostEqual(self.value(main.inputs["Coat Weight"], node, game_match=False), 0.8)
                self.assertEqual(self.value(main.inputs["Coat Weight"], node, game_match=True), 0.0)
                self.assertAlmostEqual(self.value(lobe.inputs["Coat Weight"], node, game_match=True), 0.8)
                self.assertIs(lobe.inputs["Coat Normal"].links[0].from_socket, main.inputs["Coat Normal"].links[0].from_socket)
                self.assertEqual(lobe.inputs["Coat Roughness"].default_value, TO_PRINCIPLED_COAT_ROUGHNESS)
                self.assertEqual(lobe.inputs["Coat IOR"].default_value, TO_PRINCIPLED_COAT_IOR)

    def test_the_lobe_weight_is_the_opacity_in_game_match_only(self) -> None:
        node, _, mix, _ = self.parts("standard")
        for alpha, discard, expected in ((1.0, 0.0, 1.0), (0.25, 0.0, 0.25), (0.25, 1.0, 0.0)):
            with self.subTest(alpha=alpha, discard=discard):
                node.inputs[base.TO_PRINCIPLED_INPUTS["alpha"]].default_value = alpha
                node.inputs[base.TO_PRINCIPLED_INPUTS["discard"]].default_value = discard
                self.assertAlmostEqual(self.value(mix.inputs["Fac"], node, game_match=True), expected)
                self.assertEqual(self.value(mix.inputs["Fac"], node, game_match=False), 0.0)

    def test_glass_unlit_and_hair_lobes_keep_their_own_closures(self) -> None:
        for lighting_type in ("glass", "unlit", "hair_lobes"):
            with self.subTest(lighting_type=lighting_type):
                tree = self.ensure(lighting_type)
                self.assertNotIn("ShaderNodeBsdfPrincipled", [n.bl_idname for n in tree.nodes])


if __name__ == "__main__":
    unittest.main()
