"""The hand ports of the game's glow shaders ``Ping`` and ``VFX_Transparent`` (WOR-3180).

The expected values come from the shaders' own formulas, written out here a second time in
plain Python, and are compared with the value of the add-on's nodes. Records are synthetic.
"""

import types
import unittest

import fake_nodes

fake_nodes.install()

import test_translated as base  # noqa: E402
from starbreaker_addon.manifest import SubmaterialRecord  # noqa: E402
from starbreaker_addon.runtime.importer.glow_surfaces import GlowSurfacesMixin  # noqa: E402
from starbreaker_addon.runtime.constants import SCENE_GAME_MATCH_FLAG_PROP  # noqa: E402
from starbreaker_addon.runtime.importer.builders import BuildersMixin  # noqa: E402

TINT, SPECULAR, EMISSIVE = (0.5, 0.25, 1.0), (0.2, 0.4, 0.6), (1.0, 0.5, 0.25)


def saturate(x):
    return min(max(x, 0.0), 1.0)


def texel(image, uv):
    """A smooth synthetic texture, different per image. ``uv`` in Blender's convention."""
    u, v = uv[0], uv[1]
    if image.startswith("ramp"):
        u = saturate(u)
        return (u, u * 0.5, u * u), 1.0
    value = 0.5 + 0.5 * (((u * 0.7 + v * 0.31 + len(image) * 0.13) % 1.0))
    return (value, value * 0.8, value * 0.6), 0.5 + 0.5 * (u % 1.0)


def record(family, params, opacity=0.5, glow=0.25, slots=("TexSlot1", "TexSlot3", "TexSlot4", "TexSlot11"), tokens=()):
    names = {"TexSlot1": "noise", "TexSlot4": "noise_two", "TexSlot3": "ramp_ring", "TexSlot11": "ramp_rim"}
    if family == "VFX_Transparent":
        names = {"TexSlot1": "colour", "TexSlot3": "mask"}
    join = lambda v: ",".join(map(str, v))  # noqa: E731
    return SubmaterialRecord.from_value({
        "shader_family": family, "submaterial_name": "glow", "activation_state": "active",
        "authored_attributes": [
            {"name": "Diffuse", "value": join(TINT)}, {"name": "Specular", "value": join(SPECULAR)},
            {"name": "Emissive", "value": join(EMISSIVE)}, {"name": "Opacity", "value": str(opacity)},
            {"name": "Glow", "value": str(glow)}],
        "decoded_feature_flags": {"tokens": list(tokens)},
        "public_params": params,
        "texture_slots": [{"slot": s, "role": "unknown", "export_path": names[s]} for s in slots if s in names],
    })


class GlowSurfaceTests(base.TranslatedCase):
    def build(self, submaterial):
        class Importer(base.Importer, BuildersMixin, GlowSurfacesMixin, base.MaterialsMixin):
            _configure_material = base.MaterialsMixin._configure_material

            def _palette_scope(self, palette=None):
                return "synthetic scope"

            def _sweep_unreachable_nodes(self, material):
                pass

            def _report_missing_palette_finish(self, material, palette):
                pass

            def _apply_material_node_layout(self, material):
                pass

            def _image_node(self, nodes, image_path, *, x, y, is_color, **kwargs):
                if image_path is None:
                    return None
                node = nodes.new("ShaderNodeTexImage")
                node.image = image_path
                colour[image_path] = is_color
                return node

        colour = self.colour = {}
        material = fake_nodes.Material("synthetic glow")
        sidecar = types.SimpleNamespace(normalized_export_relative_path="Data/synthetic.materials.json", source_material_path=None)
        Importer(self.root)._build_managed_material(material, "", sidecar, submaterial, None, "synthetic identity")
        return material

    def seen(self, material, **context):
        """(light added, share of the background that stays) for a camera ray."""
        nodes = material.node_tree.nodes
        self.assertFalse([n for n in nodes if n.bl_idname == "ShaderNodeBsdfPrincipled"], "a lit, solid surface")
        output = next(n for n in nodes if n.bl_idname == "ShaderNodeOutputMaterial")
        add = output.inputs[0].links[0].from_node
        self.assertEqual(add.bl_idname, "ShaderNodeAddShader")
        view = fake_nodes.FakeContext(image=texel, **context)
        parts = {link.from_node.bl_idname: link.from_node for s in add.inputs for link in s.links}

        def value(socket):
            if not socket.links:
                return socket.default_value[:3]
            return fake_nodes.vec(fake_nodes.evaluate(socket.links[0].from_socket, view))[:3]

        return value(parts["ShaderNodeEmission"].inputs[0]), value(parts["ShaderNodeBsdfTransparent"].inputs[0])

    def assert_close(self, got, wanted):
        for a, b in zip(got, wanted, strict=True):
            self.assertAlmostEqual(a, b, places=5)

    PING = {"IntersectionWeight": 2.0, "IntersectionRingSoftening": 0, "IntersectionRimSoftening": 0, "RimWeight": 0.8,
            "OuterRimPower": 3.0, "InnerRimPower": 2.0, "NoiseOctave0": 0.5, "NoiseOctave1": 0.6}

    @staticmethod
    def ping(params, uv, facing, opacity, glow, ring=True, rim=True):
        """``PingPS`` at the time 0, with the surface behind out of reach of the intersection."""
        near = params["IntersectionWeight"] * min(1.0, 1.0 / max(params["IntersectionRimSoftening"], 1.0)) ** 2
        edge = ((1 - facing) ** params["OuterRimPower"] * 10 * params["RimWeight"] + facing ** params["InnerRimPower"]) * 0.1 * params["RimWeight"]

        def noise(name):
            def sample(scale, offset, shift):  # the game's V runs down
                u = uv[0] * scale[0] + offset[0] + shift
                v = (1 - uv[1]) * scale[1] + offset[1] + shift
                return saturate(texel(name, (u, 1 - v))[0][0] * 2 - 1) ** 8
            small = (params["NoiseOctave0"], params["NoiseOctave1"])
            large = (4 * small[0], 2 * small[1])
            first = sample(small, (0.2, 0.7), 0.0)
            second = sample(large, (0.4, 0.2), first * 0.05) + first
            return sample(small, (0.2, 0.7), second * 0.05) + second

        ring_colour = texel("ramp_ring", (0.0, 0.0))[0] if ring else (1, 1, 1)
        rim_colour = texel("ramp_rim", (edge * near, 0.0))[0] if rim else (1, 1, 1)
        scale = max(400 * glow * glow, 1) * min(opacity, 0.99)
        return [(ring_colour[i] * TINT[i] * noise("noise") + rim_colour[i] * SPECULAR[i] * noise("noise_two")) * scale * EMISSIVE[i]
                for i in range(3)]

    def test_ping_adds_its_light_and_hides_nothing(self):
        for facing, opacity, glow, softening in ((0.8, 1.0, 0.25, 0), (0.1, 0.5, 0.01, 0), (0.95, 0.5, 0.25, 2.0)):
            with self.subTest(facing=facing, opacity=opacity, glow=glow, softening=softening):
                params = {**self.PING, "IntersectionRimSoftening": softening}
                material = self.build(record("Ping", params, opacity, glow))
                light, behind = self.seen(material, incoming=(0.0, (1 - facing**2) ** 0.5, facing))
                self.assertEqual(tuple(behind), (1.0, 1.0, 1.0))
                self.assertGreater(sum(light), 0.0)
                self.assert_close(light, self.ping(params, (0.3, 0.6), facing, opacity, glow))

    def test_ping_shows_from_behind(self):
        front = self.seen(self.build(record("Ping", self.PING)), incoming=(0.0, 0.6, 0.8))[0]
        behind = self.seen(self.build(record("Ping", self.PING)), incoming=(0.0, 0.6, -0.8))[0]
        self.assert_close(front, behind)

    def test_ping_with_no_ring_gradient_uses_the_white_default_of_the_slot(self):
        light, _ = self.seen(self.build(record("Ping", self.PING, slots=("TexSlot1", "TexSlot4", "TexSlot11"))))
        self.assert_close(light, self.ping(self.PING, (0.3, 0.6), 0.8, 0.5, 0.25, ring=False))

    def test_ping_reads_its_noise_as_stored_and_its_gradients_as_colour(self):
        self.build(record("Ping", self.PING))
        self.assertEqual(self.colour, {"noise": False, "noise_two": False, "ramp_ring": True, "ramp_rim": True})

    VFX = {"Contrast": 2.0, "EdgeFadeWidth": 1.0, "EdgeFadeCurve": 1.0, "DistFadeFarStart": 0, "DistFadeFarEnd": 10,
           "DistFadeCloseStart": 1, "DistFadeCloseEnd": 8, "DistanceFadeController": 0.5, "StaticAlphaTileScale": 2.0}

    @staticmethod
    def vfx(facing, distance, opacity, glow, vertex_alpha):
        smooth = lambda x: x * x * (3 - 2 * x)  # noqa: E731
        colour, alpha = texel("colour", (0.3, 0.6))
        alpha *= texel("mask", (0.6, 1 - 0.4 * 2))[1]
        alpha *= smooth(saturate((distance - 1) / 8)) ** (10**0.5) * smooth(1 - saturate(distance / 10)) ** (10**0.5)
        alpha = (alpha * facing**2) ** 2 * vertex_alpha * opacity**2
        return [colour[i] ** 2 * TINT[i] * (1 + 400 * glow * glow) * alpha for i in range(3)], alpha

    def test_vfx_transparent_covers_by_its_alpha_and_is_not_lit(self):
        for tokens in ((), ("ADDITIVE_BLENDING",)):
            with self.subTest(tokens=tokens):
                material = self.build(record("VFX_Transparent", self.VFX, tokens=tokens))
                light, behind = self.seen(material, view_distance=5.0, vertex_alpha=0.4)
                wanted, alpha = self.vfx(0.8, 5.0, 0.5, 0.25, 0.4)
                self.assertGreater(alpha, 0.0)
                self.assert_close(light, wanted)
                self.assert_close(behind, (1.0,) * 3 if tokens else (1 - alpha,) * 3)

    def test_vfx_transparent_with_no_authored_fade_does_not_fade_with_distance(self):
        submaterial = record("VFX_Transparent", {}, slots=("TexSlot1",))
        near, far = (self.seen(self.build(submaterial), view_distance=d)[0] for d in (0.5, 5000.0))
        self.assertGreater(sum(near), 0.0)
        self.assert_close(near, far)

    def test_vfx_transparent_with_contrast_and_no_colour_file_is_white(self):
        light, behind = self.seen(self.build(record("VFX_Transparent", {"Contrast": 2.0}, slots=())), vertex_alpha=0.4)
        alpha = 0.8**2 * 0.4 * 0.5**2
        self.assert_close(light, [c * (1 + 400 * 0.25**2) * alpha for c in TINT])
        self.assert_close(behind, (1 - alpha,) * 3)

    def test_a_glow_surface_is_drawn_blended(self):
        for family in ("Ping", "VFX_Transparent"):
            material = self.build(record(family, {}))
            self.assertEqual(getattr(material, "surface_render_method", "BLENDED"), "BLENDED")

    def test_in_game_match_the_glow_lights_nothing(self):
        flag = {"scene": {SCENE_GAME_MATCH_FLAG_PROP: 1.0}}
        for family in ("Ping", "VFX_Transparent"):
            material = self.build(record(family, {}))
            self.assertGreater(sum(self.seen(material, **flag)[0]), 0.0)
            self.assertEqual(sum(self.seen(material, ray="diffuse", **flag)[0]), 0.0)


if __name__ == "__main__":
    unittest.main()
