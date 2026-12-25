"""Which materials a host clone must not hide, and the stamps of a relief decal (WOR-3529). bpy-free."""

from __future__ import annotations

import unittest

import test_decal_offset  # noqa: F401  (sets up the stub modules)
from starbreaker_addon.runtime.importer.relief_pom_host_foreign_cover import (
    alpha_map_path,
    cover_kind,
    grid_weights,
    stamps,
)


def record(*tokens, family="Illum", strength=0.0, opacity="1", **extra):
    return {
        "shader_family": family,
        "decoded_feature_flags": {"tokens": list(tokens)},
        "emissive": {"color": [1.0, 1.0, 1.0], "strength": strength},
        "authored_attributes": [{"name": "Opacity", "value": opacity}],
        **extra,
    }


class CoverKindTests(unittest.TestCase):
    def test_an_illum_that_glows_is_a_light(self) -> None:
        self.assertEqual(cover_kind(record(strength=1.0)), "light")
        self.assertIsNone(cover_kind(record()))

    def test_a_glow_card_that_blends_is_a_light(self) -> None:
        # WOR-3725: the lamps of the X1 and the Buccaneer (opacity) and the Prospector (additive).
        self.assertEqual(cover_kind(record(strength=1.0, opacity="0.19")), "light")
        additive = [{"name": "Opacity", "value": "1"}, {"name": "MtlFlags", "value": "4"}]
        self.assertEqual(cover_kind(record(strength=1.0, authored_attributes=additive)), "light")
        self.assertIsNone(cover_kind(record(opacity="0.19")))

    def test_a_black_glow_is_no_light(self) -> None:
        self.assertIsNone(cover_kind(record(emissive={"color": [0.0, 0.0, 0.0], "strength": 1.0})))

    def test_a_hull_with_an_emittance_map_is_no_light(self) -> None:
        self.assertIsNone(cover_kind(record(family="HardSurface", strength=1.0)))

    def test_the_map_of_a_colour_decal_decides(self) -> None:
        self.assertEqual(cover_kind(record("DECAL")), "decal")
        self.assertEqual(cover_kind(record(family="MeshDecal")), "decal")

    def test_a_relief_decal_is_no_cover(self) -> None:
        self.assertIsNone(cover_kind(record("DECAL", "PARALLAX_OCCLUSION_MAPPING")))
        flags = [{"name": "MtlFlags", "value": str(0x20000000)}]
        self.assertIsNone(cover_kind(record("DECAL", authored_attributes=flags)))

    def test_a_palette_stencil_is_a_marking(self) -> None:
        self.assertEqual(cover_kind(record("DECAL", "STENCIL_MAP", virtual_inputs=["$TintPaletteDecal"])), "marking")


class AlphaMapTests(unittest.TestCase):
    def slot(self, **extra):
        return {"texture_slots": [{"slot": "TexSlot1", "export_path": "a.png", **extra}]}

    def test_a_virtual_or_moving_map_is_not_read(self) -> None:
        self.assertEqual(alpha_map_path(self.slot()), "a.png")
        self.assertIsNone(alpha_map_path(self.slot(is_virtual=True)))
        self.assertIsNone(alpha_map_path(self.slot(authored_child_blocks=[{"tag": "TexMod"}])))


class StampTests(unittest.TestCase):
    def test_faces_that_share_a_corner_are_one_stamp(self) -> None:
        self.assertEqual(sorted(map(sorted, stamps({1: "ab", 2: "cd", 3: "bc", 4: "xy"}))), [[1, 2, 3], [4]])

    def test_the_samples_are_inside_the_triangle(self) -> None:
        self.assertEqual(len(grid_weights()), 136)
        self.assertTrue(all(min(w) > 0.0 and abs(sum(w) - 1.0) < 1e-9 for w in grid_weights()))


if __name__ == "__main__":
    unittest.main()
