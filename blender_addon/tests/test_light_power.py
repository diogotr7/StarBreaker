"""Engine light rule: Blender power per unit of authored intensity (WOR-1331).

Rule: docs/engine-light-ambient-exposure-rule.md sections 1-3. Field values
below are synthetic.
"""
import importlib.util
import math
from pathlib import Path
import unittest

PATH = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime/importer/light_power.py"
SPEC = importlib.util.spec_from_file_location("light_power_under_test", PATH)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class PowerPerIntensityTests(unittest.TestCase):
    def test_point_power_is_four_pi_squared_bulb_radius_squared(self):
        raw = {"light_type": "Omni", "bulb_radius_m": 0.3, "attenuation_tweak": 1.0}
        self.assertAlmostEqual(MODULE.power_per_intensity("POINT", raw), 4 * math.pi ** 2 * 0.09)

    def test_spot_divides_by_attenuation_tweak_squared(self):
        raw = {"light_type": "Projector", "bulb_radius_m": 0.2, "attenuation_tweak": 0.5}
        self.assertAlmostEqual(MODULE.power_per_intensity("SPOT", raw), 4 * math.pi ** 2 * 0.04 / 0.25)

    def test_area_power_is_pi_squared_plane_area(self):
        raw = {"light_type": "Planar", "plane_width_m": 1.5, "plane_height_m": 0.25,
               "bulb_radius_m": 9.0, "attenuation_tweak": 1.0}
        self.assertAlmostEqual(MODULE.power_per_intensity("AREA", raw), math.pi ** 2 * 1.5 * 0.25)

    def test_zero_bulb_radius_gives_zero_power(self):
        raw = {"light_type": "Omni", "bulb_radius_m": 0.0, "attenuation_tweak": 1.0}
        self.assertEqual(MODULE.power_per_intensity("POINT", raw), 0.0)

    def test_old_package_without_fields_has_no_engine_power(self):
        self.assertIsNone(MODULE.power_per_intensity("POINT", {"light_type": "Omni"}))
        self.assertIsNone(MODULE.power_per_intensity("AREA", {"plane_width_m": 1.0}))

    def test_ambient_and_sun_keep_their_own_path(self):
        raw = {"bulb_radius_m": 0.3, "attenuation_tweak": 1.0}
        self.assertIsNone(MODULE.power_per_intensity("POINT", {**raw, "semantic_light_kind": "ambient_proxy"}))
        self.assertIsNone(MODULE.power_per_intensity("POINT", {**raw, "light_type": "Ambient"}))
        self.assertIsNone(MODULE.power_per_intensity("SUN", raw))


class AffectsSurfacesTests(unittest.TestCase):
    def test_only_explicit_false_turns_a_light_off(self):
        self.assertFalse(MODULE.affects_surfaces({"affects_objects": False}))
        self.assertTrue(MODULE.affects_surfaces({"affects_objects": True}))
        self.assertTrue(MODULE.affects_surfaces({"affects_objects": None}))
        self.assertTrue(MODULE.affects_surfaces({}))


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
