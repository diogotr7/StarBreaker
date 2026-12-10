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


class CyclesWindowTests(unittest.TestCase):
    """Rule section 2, "Cycles window" (WOR-1361)."""

    RAW = {"light_type": "Omni", "bulb_radius_m": 0.2, "attenuation_tweak": 1.0, "radius_m": 8.0}

    def test_point_and_spot_get_the_window_others_do_not(self):
        self.assertEqual(MODULE.cycles_window("POINT", self.RAW), (0.2, 1.0, 8.0))
        self.assertEqual(MODULE.cycles_window("SPOT", {**self.RAW, "light_type": "Projector"}), (0.2, 1.0, 8.0))
        self.assertIsNone(MODULE.cycles_window("SUN", self.RAW))
        self.assertIsNone(MODULE.cycles_window("AREA", {**self.RAW, "plane_width_m": 1.0, "plane_height_m": 1.0}))
        self.assertIsNone(MODULE.cycles_window("POINT", {**self.RAW, "light_type": "Ambient"}))
        self.assertIsNone(MODULE.cycles_window("POINT", {"light_type": "Omni"}))
        self.assertIsNone(MODULE.cycles_window("POINT", {**self.RAW, "bulb_radius_m": 0.0}))

    def test_fade_fraction_is_the_rule_stand_in(self):
        self.assertEqual(MODULE.FORCED_FADE_FRACTION, 0.2)

    def test_strength_is_engine_distance_terms_over_far_field_power(self):
        window = (0.2, 1.0, 8.0)
        self.assertAlmostEqual(MODULE.window_strength(window, 4.0), 1.0)  # d < 0.8 R
        self.assertAlmostEqual(MODULE.window_strength(window, 7.2), 0.25)  # ((1 - 0.9) / 0.2)^2
        self.assertEqual(MODULE.window_strength(window, 8.5), 0.0)  # past R
        # t != 1: times the far-field power 4 pi^2 rb^2 / t^2 and 1/(4 pi^2 d^2) it is phys(d).
        tweak, d = (0.2, 0.5, 8.0), 2.0
        engine = 1.0 / (1.0 + 0.5 * (d / 0.2 - 1.0)) ** 2
        self.assertAlmostEqual(MODULE.window_strength(tweak, d) * 0.04 / (0.25 * d * d), engine)

    def test_built_tree_evaluates_to_the_window(self):
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        fake_nodes.install(self)
        tree = fake_nodes.Tree("light")
        for window in ((0.2, 1.0, 8.0), (0.05, 0.5, 3.0)):
            strength = MODULE.build_window(tree, window)
            for d in (0.01, 0.1, 1.0, 2.0, 2.5, 2.9, 7.0, 7.9, 9.0):
                value = fake_nodes.evaluate(strength, fake_nodes.FakeContext(ray_length=d))
                self.assertAlmostEqual(value, MODULE.window_strength(window, d), places=6, msg=(window, d))

    def _fake_light(self):
        import sys
        from types import SimpleNamespace
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        bpy = fake_nodes.install(self)
        return fake_nodes, bpy, SimpleNamespace(use_nodes=False, node_tree=fake_nodes.Tree("light"))

    def test_plain_lamp_gets_emission_driven_by_the_window(self):
        fake_nodes, _, light = self._fake_light()
        MODULE.wire_light_window(light, (0.2, 1.0, 8.0))
        self.assertTrue(light.use_nodes)
        output = next(n for n in light.node_tree.nodes if n.bl_idname == "ShaderNodeOutputLight")
        emission = output.inputs["Surface"].links[0].from_node
        strength = emission.inputs["Strength"].links[0].from_socket
        value = fake_nodes.evaluate(strength, fake_nodes.FakeContext(ray_length=7.2))
        self.assertAlmostEqual(value, 0.25, places=6)

    def test_gobo_lamp_keeps_its_gobo_strength_as_a_factor(self):
        fake_nodes, bpy, light = self._fake_light()
        group = bpy.data.node_groups.new("StarBreaker Runtime Gobo", "ShaderNodeTree")
        group.interface.new_socket("Gobo Image", "INPUT", "NodeSocketColor")
        group.interface.new_socket("Strength", "INPUT", "NodeSocketFloat")
        group.interface.new_socket("Shader", "OUTPUT", "NodeSocketShader")
        gobo = light.node_tree.nodes.new("ShaderNodeGroup")
        gobo.node_tree = group
        gobo.inputs["Strength"].default_value = 3.0
        MODULE.wire_light_window(light, (0.2, 1.0, 8.0))
        self.assertIn(gobo, light.node_tree.nodes)
        strength = gobo.inputs["Strength"].links[0].from_socket
        value = fake_nodes.evaluate(strength, fake_nodes.FakeContext(ray_length=7.2))
        self.assertAlmostEqual(value, 3.0 * 0.25, places=6)


class AffectsSurfacesTests(unittest.TestCase):
    def test_only_explicit_false_turns_a_light_off(self):
        self.assertFalse(MODULE.affects_surfaces({"affects_objects": False}))
        self.assertTrue(MODULE.affects_surfaces({"affects_objects": True}))
        self.assertTrue(MODULE.affects_surfaces({"affects_objects": None}))
        self.assertTrue(MODULE.affects_surfaces({}))


class MakesLampTests(unittest.TestCase):
    def test_ambient_light_makes_no_lamp(self):
        # An engine Ambient light scales the ambient (probe) term; it adds no light (WOR-1448).
        self.assertFalse(MODULE.makes_lamp({"light_type": "Ambient", "semantic_light_kind": "ambient_proxy"}))
        self.assertFalse(MODULE.makes_lamp({"semantic_light_kind": "ambient_proxy"}))
        self.assertFalse(MODULE.makes_lamp({"light_type": "Ambient"}))

    def test_flare_light_makes_no_lamp_and_other_lights_do(self):
        self.assertFalse(MODULE.makes_lamp({"light_type": "Omni", "affects_objects": False}))
        self.assertTrue(MODULE.makes_lamp({"light_type": "Omni", "semantic_light_kind": "point"}))
        self.assertTrue(MODULE.makes_lamp({}))


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
