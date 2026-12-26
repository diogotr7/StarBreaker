"""Which relief faces without a host clone lie over a light (WOR-3689). bpy-free."""

from __future__ import annotations

import unittest
from unittest import mock

import test_decal_offset  # noqa: F401  (sets up the stub modules)
from starbreaker_addon.runtime.importer.relief_pom_over_light import (
    blended_light_slots,
    faces_over_light,
    light_slots,
)


class Material(dict):
    """A stand-in with the custom properties of a material."""


def illum(strength, tokens=(), opacity="1"):
    return Material(
        starbreaker_submaterial_json=(
            '{"shader_family": "Illum", "emissive": {"color": [1, 1, 1], "strength": %s},'
            ' "decoded_feature_flags": {"tokens": [%s]},'
            ' "authored_attributes": [{"name": "Opacity", "value": "%s"}]}'
        ) % (strength, ", ".join(f'"{t}"' for t in tokens), opacity)
    )


class LightSlotTests(unittest.TestCase):
    def test_only_a_glowing_illum_is_a_light(self) -> None:
        slots = [{0: illum(1.0), 1: illum(0.0)}, {}, {3: illum(1.0, ["DECAL"]), 4: illum(0.5), 5: Material()}]
        self.assertEqual(light_slots(slots), {(0, 0), (2, 4)})

    def test_a_light_that_blends_is_no_host_so_it_is_listed_apart(self) -> None:
        card = illum(1.0, opacity="0.19")
        slots = [{0: illum(1.0), 1: card}, {2: illum(0.0, opacity="0.19"), 3: illum(1.0, ["DECAL"], "0.19")}]
        self.assertEqual(blended_light_slots(slots), [{1: card}, {}])


class FacesOverLightTests(unittest.TestCase):
    """A face is one triangle (0, 0), (1, 0), (0, 1): points are complex numbers x + yi."""

    TRIANGLE = [((0j, 1 + 0j, 1j), 1.0)]

    def over(self, light_at):
        rays = [(7, 1 / 3 + 1j / 3, None, 1.0, 0.0)]
        return faces_over_light(rays, lambda _face: self.TRIANGLE, lambda point, *_: light_at(point))

    def test_a_face_on_a_light_is_over_it(self) -> None:
        self.assertEqual(self.over(lambda p: True), {7})

    def test_a_panel_line_beside_the_light_stays(self) -> None:
        self.assertEqual(self.over(lambda p: False), set())
        self.assertEqual(self.over(lambda p: p.real > 0.6), set())

    def test_a_small_light_under_the_middle_of_a_large_face_does_not_clear_it(self) -> None:
        self.assertEqual(self.over(lambda p: abs(p - (1 + 1j) / 3) < 0.1), set())

    def test_the_part_past_every_surface_does_not_count(self) -> None:
        self.assertEqual(self.over(lambda p: True if p.real < 0.4 and p.imag < 0.4 else None), {7})

    def test_a_face_over_nothing_stays(self) -> None:
        self.assertEqual(self.over(lambda p: None), set())


class ClearVariantTests(unittest.TestCase):
    def test_the_sampling_does_not_depend_on_when_the_decal_was_made(self) -> None:
        # A finished decal of the exporter already has the sampling of the lighting mode when the
        # clear variant is made of it; one that the add-on builds gets it later (WOR-3845).
        from starbreaker_addon.runtime.importer import relief_pom_host_binding as binding

        for sampling in ("AUTO", "NONE"):
            with self.subTest(decal=sampling), mock.patch.object(binding, "bpy") as bpy:
                bpy.data.materials.get.return_value = None
                decal, importer = mock.MagicMock(), mock.MagicMock()
                clear = decal.copy.return_value
                clear.cycles.emission_sampling = sampling
                importer._decal_host_variant_base_material.return_value = decal
                importer._decal_host_variant_was_issued.return_value = False
                self.assertIs(binding.ensure_relief_pom_clear_variant(importer, decal), clear)
                self.assertEqual(clear.cycles.emission_sampling, "AUTO")


if __name__ == "__main__":
    unittest.main()
