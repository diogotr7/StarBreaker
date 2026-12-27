"""Light power of a light state (``runtime/importer/light_power.py``), without Blender."""

from __future__ import annotations

import math
import unittest

import fake_nodes

fake_nodes.install()

from starbreaker_addon.runtime import constants  # noqa: E402
from starbreaker_addon.runtime.importer import light_power  # noqa: E402


class LightPowerTests(unittest.TestCase):
    def test_energy_lumens_to_watts_point(self):
        self.assertAlmostEqual(
            light_power._light_energy_to_blender(200.0, "POINT"),
            200.0 * constants.LIGHT_CANDELA_TO_WATT * constants.LIGHT_VISUAL_GAIN,
            places=6,
        )

    def test_energy_lumens_to_watts_spot(self):
        self.assertAlmostEqual(
            light_power._light_energy_to_blender(400.0, "SPOT"),
            400.0 * constants.LIGHT_CANDELA_TO_WATT * constants.LIGHT_VISUAL_GAIN,
            places=6,
        )

    def test_energy_ambient_proxy_skips_visual_gain(self):
        self.assertAlmostEqual(
            light_power._light_energy_to_blender(400.0, "POINT", semantic_light_kind="ambient_proxy"),
            400.0 * constants.LIGHT_CANDELA_TO_WATT,
            places=6,
        )

    def test_energy_sun_uses_photopic_peak(self):
        self.assertAlmostEqual(
            light_power._light_energy_to_blender(683.0, "SUN"),
            683.0 / constants.GLTF_PBR_WATTS_TO_LUMENS,
            places=6,
        )

    def test_energy_area_uses_raw_lumens_without_visual_gain(self):
        self.assertAlmostEqual(
            light_power._light_energy_to_blender(2_000_000.0, "AREA", intensity_raw=10_000.0),
            10_000.0 / constants.LUMENS_PER_WATT_WHITE,
            places=6,
        )

    def test_energy_area_falls_back_to_export_scale_when_raw_missing(self):
        self.assertAlmostEqual(
            light_power._light_energy_to_blender(2_000_000.0, "AREA"),
            (2_000_000.0 / constants.SC_LIGHT_CANDELA_SCALE) / constants.LUMENS_PER_WATT_WHITE,
            places=6,
        )

    def test_engine_power_per_intensity_replaces_legacy_gain(self):
        # WOR-1331: with the engine factor, energy = intensity_raw * factor,
        # whatever the candela proxy and light type.
        for light_type in ("POINT", "SPOT", "AREA"):
            self.assertAlmostEqual(
                light_power._light_energy_to_blender(
                    1500.0, light_type, intensity_raw=0.5, power_per_intensity=3.0),
                1.5,
                places=6,
            )
        self.assertEqual(
            light_power._light_energy_to_blender(
                0.0, "POINT", intensity_raw=-1.0, power_per_intensity=3.0),
            0.0,
        )

    def test_negative_intensity_clamps_to_zero(self):
        self.assertEqual(light_power._light_energy_to_blender(-42.0, "POINT"), 0.0)

    def test_candela_to_watt_constant_sane(self):
        # KHR_lights_punctual: candela -> luminous flux (4π) -> Watts (/683)
        expected = (4.0 * math.pi) / 683.0
        self.assertAlmostEqual(constants.LIGHT_CANDELA_TO_WATT, expected, places=6)

    def test_visual_gain_is_positive(self):
        self.assertGreaterEqual(constants.LIGHT_VISUAL_GAIN, 1.0)


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
