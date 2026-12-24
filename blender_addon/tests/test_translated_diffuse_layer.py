"""``SB To Principled``: in Game match the specular is added to the diffuse, not layered over it (WOR-2092).

The engine lights the diffuse with ``DiffuseLambert(NdotL) = NdotL`` and adds the specular
(``diffuse * Albedo + specular``): no Fresnel term takes light from the diffuse. Cycles'
Principled BSDF puts its dielectric specular as a layer over the diffuse and dims the diffuse by
the layer's albedo, more at glancing views (400i white paint: diffuse colour 0.68 face-on, 0.50
where the glossy colour is above 0.2; the game's albedo is a flat 0.672). In Game match the main
Principled has no dielectric specular (Specular IOR Level 0) and no coat; a Glossy BSDF gives the
specular and a second Principled with a black base the coat, added with the opacity as their weight.
Realistic keeps the layers, except on a print, whose reflection is full (WOR-3546).

The Glossy colour is the engine's environment Fresnel (WOR-2441): ``ShadeLib`` ``EnvProbeGGXApprox``,
``lerp(F0, saturate(mean(F0) / 0.02), (1 - N.V)^5 / (40 - 39 * gloss))``, times
``1 - coat * lerp(0.02, 1, (1 - N.V)^5)`` (``MergedTiledShading``). It stays near F0 at a grazing
view, where Principled's Fresnel goes to white.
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

    def group(self, lighting_type: str, is_print: bool = False):
        tree = self.ensure(lighting_type, is_print)
        node = base.fake_nodes.Nodes(base.fake_nodes.Tree(f"outer-{lighting_type}")).new("ShaderNodeGroup")
        node.node_tree = tree
        output = next(n for n in tree.nodes if n.bl_idname == "NodeGroupOutput")
        return tree, node, output.inputs["Shader"].links[0].from_node

    def value(self, socket, node, game_match: bool):
        context = base.fake_nodes.FakeContext(scene={self.flag_name: 1.0 if game_match else 0.0})
        if not socket.links:
            return socket.default_value
        return base.fake_nodes.evaluate(socket.links[0].from_socket, context, (node, None))

    def parts(self, lighting_type: str, is_print: bool = False):
        tree, node, top = self.group(lighting_type, is_print)
        self.assertEqual(top.bl_idname, "ShaderNodeAddShader")
        main = top.inputs[0].links[0].from_node
        mix = top.inputs[1].links[0].from_node
        self.assertEqual((main.bl_idname, mix.bl_idname), ("ShaderNodeBsdfPrincipled", "ShaderNodeMixShader"))
        self.assertEqual(mix.inputs[1].links, [], "Realistic side of the mix: no closure")
        added = mix.inputs[2].links[0].from_node
        self.assertEqual(added.bl_idname, "ShaderNodeAddShader")
        lobe, glossy = (added.inputs[i].links[0].from_node for i in (0, 1))
        self.assertEqual((lobe.bl_idname, glossy.bl_idname), ("ShaderNodeBsdfPrincipled", "ShaderNodeBsdfAnisotropic"))
        # The main Principled is the first one, so readers that take the first find it.
        self.assertIs(next(n for n in tree.nodes if n.bl_idname == "ShaderNodeBsdfPrincipled"), main)
        return node, main, mix, lobe, glossy

    def test_game_match_takes_the_specular_layer_off_the_diffuse(self) -> None:
        for lighting_type in LIT_TYPES:
            with self.subTest(lighting_type=lighting_type):
                node, main, _, _, _ = self.parts(lighting_type)
                level = main.inputs["Specular IOR Level"]
                self.assertEqual(self.value(level, node, game_match=False), NEUTRAL_SPECULAR)
                self.assertEqual(self.value(level, node, game_match=True), 0.0)

    def test_the_added_lobes_are_the_same_specular_and_a_coat_on_black(self) -> None:
        for lighting_type in LIT_TYPES:
            with self.subTest(lighting_type=lighting_type):
                node, main, _, lobe, glossy = self.parts(lighting_type)
                self.assertEqual(tuple(lobe.inputs["Base Color"].default_value[:3]), (0.0, 0.0, 0.0))
                self.assertEqual(lobe.inputs["Base Color"].links, [])
                # The specular is the Glossy lobe: the coat lobe has none of its own.
                self.assertEqual(lobe.inputs["Specular IOR Level"].default_value, 0.0)
                self.assertEqual(lobe.inputs["Specular IOR Level"].links, [])
                self.assertEqual(glossy.distribution, "MULTI_GGX")
                for name in ("Roughness", "Normal"):
                    self.assertIs(glossy.inputs[name].links[0].from_socket, main.inputs[name].links[0].from_socket, name)
                self.assertIs(lobe.inputs["Normal"].links[0].from_socket, main.inputs["Normal"].links[0].from_socket)
                # Its weight is the opacity (the mix factor), so it has no alpha or glow of its own.
                for name in ("Alpha", "Emission Color", "Sheen Weight"):
                    self.assertEqual(lobe.inputs[name].links, [], name)

    def test_game_match_moves_the_coat_off_the_diffuse_onto_the_added_lobe(self) -> None:
        # The engine's coat adds a reflection (ShadeLib SpecularGGX: + clearCoat * ccD * ccG * ccF) and
        # lerps only the specular to the coat's probe reflection (MergedTiledShading): it never dims the diffuse.
        from starbreaker_addon.runtime.constants import TO_PRINCIPLED_COAT_IOR, TO_PRINCIPLED_COAT_ROUGHNESS

        for lighting_type in LIT_TYPES:
            with self.subTest(lighting_type=lighting_type):
                node, main, _, lobe, _ = self.parts(lighting_type)
                node.inputs[base.TO_PRINCIPLED_INPUTS["coat"]].default_value = 0.8
                self.assertAlmostEqual(self.value(main.inputs["Coat Weight"], node, game_match=False), 0.8)
                self.assertEqual(self.value(main.inputs["Coat Weight"], node, game_match=True), 0.0)
                self.assertAlmostEqual(self.value(lobe.inputs["Coat Weight"], node, game_match=True), 0.8)
                self.assertIs(lobe.inputs["Coat Normal"].links[0].from_socket, main.inputs["Coat Normal"].links[0].from_socket)
                self.assertEqual(lobe.inputs["Coat Roughness"].default_value, TO_PRINCIPLED_COAT_ROUGHNESS)
                self.assertEqual(lobe.inputs["Coat IOR"].default_value, TO_PRINCIPLED_COAT_IOR)

    def test_the_lobe_weight_is_the_opacity_in_game_match_only(self) -> None:
        node, _, mix, _, _ = self.parts("standard")
        for alpha, discard, expected in ((1.0, 0.0, 1.0), (0.25, 0.0, 0.25), (0.25, 1.0, 0.0)):
            with self.subTest(alpha=alpha, discard=discard):
                node.inputs[base.TO_PRINCIPLED_INPUTS["alpha"]].default_value = alpha
                node.inputs[base.TO_PRINCIPLED_INPUTS["discard"]].default_value = discard
                self.assertAlmostEqual(self.value(mix.inputs["Fac"], node, game_match=True), expected)
                self.assertEqual(self.value(mix.inputs["Fac"], node, game_match=False), 0.0)

    def env_fresnel(self, lighting_type: str, reflectance, smoothness: float, coat: float, cosine: float):
        node, _, _, _, glossy = self.parts(lighting_type)
        inputs = base.TO_PRINCIPLED_INPUTS
        node.inputs[inputs["reflectance"]].default_value = reflectance
        node.inputs[inputs["smoothness"]].default_value = smoothness
        node.inputs[inputs["coat"]].default_value = coat
        node.inputs[inputs["normal"]].default_value = (0.0, 0.0, 1.0)
        sine = (1.0 - cosine * cosine) ** 0.5
        context = base.fake_nodes.FakeContext(scene={self.flag_name: 1.0}, incoming=(0.0, sine, cosine))
        colour = glossy.inputs["Color"]
        return base.fake_nodes.evaluate(colour.links[0].from_socket, context, (node, None))

    def test_the_specular_colour_is_the_engine_environment_fresnel(self) -> None:
        # Aurora Mk2 Shimmerscale: green F0 over a purple diffuse (WOR-2441).
        green, gloss = (0.0513, 0.5776, 0.2159), 0.656
        mean = sum(green) / 3.0
        for cosine in (1.0, 0.5, 0.0):
            with self.subTest(cosine=cosine):
                weight = (1.0 - cosine) ** 5 / (40.0 - 39.0 * gloss)
                expected = [f0 + (min(mean / 0.02, 1.0) - f0) * weight for f0 in green]
                for got, want in zip(self.env_fresnel("standard", green, gloss, 0.0, cosine), expected):
                    self.assertAlmostEqual(got, want, places=5)
        # Face-on it is F0; at a grazing view it stays green, not white (Principled's Fresnel).
        self.assertLess(self.env_fresnel("standard", green, gloss, 0.0, 0.0)[0], 0.2)

    def test_the_coat_takes_its_share_of_the_specular(self) -> None:
        # MergedTiledShading: specular = lerp(specular, coat reflection, envFresnel.a * coat), a = lerp(0.02, 1, F).
        f0 = (0.04, 0.04, 0.04)
        for cosine in (1.0, 0.0):
            with self.subTest(cosine=cosine):
                bare = self.env_fresnel("clear_coat", f0, 0.5, 0.0, cosine)
                coated = self.env_fresnel("clear_coat", f0, 0.5, 0.8, cosine)
                share = 0.02 + (1.0 - 0.02) * (1.0 - cosine) ** 5
                for got, want in zip(coated, bare):
                    self.assertAlmostEqual(got, want * (1.0 - 0.8 * share), places=5)

    def base_colour(self, lighting_type: str, albedo, reflectance, game_match: bool):
        node, main, _, _, _ = self.parts(lighting_type)
        node.inputs[base.TO_PRINCIPLED_INPUTS["albedo"]].default_value = albedo
        node.inputs[base.TO_PRINCIPLED_INPUTS["reflectance"]].default_value = reflectance
        return tuple(self.value(main.inputs["Base Color"], node, game_match))[:3]

    def test_realistic_dims_the_diffuse_by_each_channel_of_a_coloured_f0(self) -> None:
        # WOR-2518. Cycles dims the layer below the dielectric specular by the LARGEST channel of the
        # layer's albedo (closure_layering_weight: 1 - reduce_max(albedo)). Its tinted Fresnel is
        # F_c = F0_c + (1 - F0_c) * s(angle), so the light left for channel c is (1 - F0_c) * (1 - s):
        # the base colour times (1 - F0_c) / (1 - max F0) gives each channel its own share at every angle.
        # Aurora Mk2 Shimmerscale: purple diffuse, green F0.
        purple, green = (0.127, 0.012, 0.150), (0.0513, 0.5776, 0.2159)
        top = max(green)
        expected = [a * (1.0 - f) / (1.0 - top) for a, f in zip(purple, green)]
        for lighting_type in ("standard", "cloth", "clear_coat", "skin"):
            with self.subTest(lighting_type=lighting_type):
                got = self.base_colour(lighting_type, purple, green, game_match=False)
                for value, want in zip(got, expected):
                    self.assertAlmostEqual(value, want, places=5)
                # Game match has no specular layer (level 0): the diffuse stays as the engine adds it.
                self.assertEqual(self.base_colour(lighting_type, purple, green, game_match=True), purple)

    def test_a_grey_f0_keeps_the_base_colour(self) -> None:
        albedo = (0.6, 0.5, 0.4)
        for value, want in zip(self.base_colour("standard", albedo, (0.04, 0.04, 0.04), game_match=False), albedo):
            self.assertAlmostEqual(value, want, places=6)

    def test_a_print_adds_its_reflection_in_both_modes(self) -> None:
        # WOR-3546, M50 decals: Specular 1,1,1 over a printed texture. A layer that reflects all light
        # leaves none for the print, so the logo was lost in Realistic. The engine adds the two.
        albedo = (0.6, 0.5, 0.1)
        for lighting_type in ("standard", "cloth", "clear_coat"):
            for game_match in (True, False):
                with self.subTest(lighting_type=lighting_type, game_match=game_match):
                    node, main, mix, _, _ = self.parts(lighting_type, is_print=True)
                    for name, value in (("albedo", albedo), ("reflectance", (1.0, 1.0, 1.0)), ("alpha", 0.25), ("coat", 0.8)):
                        node.inputs[base.TO_PRINCIPLED_INPUTS[name]].default_value = value
                    self.assertEqual(self.value(mix.inputs["Fac"], node, game_match), 0.25)
                    self.assertEqual(self.value(main.inputs["Specular IOR Level"], node, game_match), 0.0)
                    self.assertEqual(self.value(main.inputs["Coat Weight"], node, game_match), 0.0)
                    self.assertEqual(tuple(self.value(main.inputs["Base Color"], node, game_match))[:3], albedo)

    def test_a_worn_pixel_of_a_print_keeps_the_layers_in_realistic(self) -> None:
        # MeshDecal blends the decal's F0 (1,1,1) with its wear colour: the worn part is a real metal.
        node, main, mix, _, _ = self.parts("standard", is_print=True)
        for reflectance in ((0.5, 0.5, 0.5), (1.0, 0.77, 0.34)):
            node.inputs[base.TO_PRINCIPLED_INPUTS["reflectance"]].default_value = reflectance
            self.assertEqual(self.value(mix.inputs["Fac"], node, False), 0.0)
            self.assertEqual(self.value(main.inputs["Specular IOR Level"], node, False), NEUTRAL_SPECULAR)
            self.assertEqual(self.value(mix.inputs["Fac"], node, True), 1.0)

    def test_the_print_group_has_the_sockets_of_its_type_and_leaves_that_group_alone(self) -> None:
        # The same sockets: a changed interface unlinks the materials of saved files (WOR-2168).
        normal, printed = self.ensure("standard"), self.ensure("standard", True)
        self.assertIsNot(normal, printed)
        self.assertEqual(printed.name, "SB To Principled Standard Print")
        sockets = [[(i.in_out, i.name, i.socket_type) for i in t.interface.items_tree] for t in (normal, printed)]
        self.assertEqual(*sockets)
        self.assertNotIn("Print", [n.label for n in normal.nodes])
        for lighting_type in ("hair", "skin", "glass", "unlit"):
            with self.assertRaises(KeyError):
                self.ensure(lighting_type, True)

    def test_a_full_reflection_is_full_in_every_channel(self) -> None:
        from starbreaker_addon.runtime.importer.specular_fresnel import is_full_reflection

        for f0 in ((1.0, 1.0, 1.0), [1.0, 1.0, 1.0], 1.0):
            self.assertTrue(is_full_reflection(f0))
        for f0 in (0.0, (0.04, 0.04, 0.04), (0.97, 0.96, 0.92), (1.0, 0.77, 0.34)):  # plastic, silver, gold
            self.assertFalse(is_full_reflection(f0))

    def test_the_base_colour_is_never_zero_or_less(self) -> None:
        # The largest channel is clamped to F0_MAX, so a channel at 1 (or an authored value above 1)
        # keeps the share of F0_MAX.
        for reflectance in ((1.0, 1.0, 1.0), (1.0, 0.77, 0.34), (1.5, 0.5, 0.5)):
            with self.subTest(reflectance=reflectance):
                colour = self.base_colour("standard", (0.2, 0.2, 0.2), reflectance, game_match=False)
                self.assertAlmostEqual(colour[0], 0.2, places=5)
                self.assertGreaterEqual(min(colour) + 1e-6, 0.2)

    def test_glass_unlit_and_hair_lobes_keep_their_own_closures(self) -> None:
        for lighting_type in ("glass", "unlit", "hair_lobes"):
            with self.subTest(lighting_type=lighting_type):
                tree = self.ensure(lighting_type)
                self.assertNotIn("ShaderNodeBsdfPrincipled", [n.bl_idname for n in tree.nodes])


if __name__ == "__main__":
    unittest.main()
