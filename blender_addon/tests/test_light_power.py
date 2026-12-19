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
    def test_point_power_is_four_pi_squared_over_tweak_squared_not_bulb(self):
        # The engine uploads I / rb_gpu^2 (WOR-1733): the far field is I / (t d)^2.
        for bulb in (0.3, 0.05, 0.0):
            raw = {"light_type": "Omni", "bulb_radius_m": bulb, "attenuation_tweak": 1.0}
            self.assertAlmostEqual(MODULE.power_per_intensity("POINT", raw), 4 * math.pi ** 2)

    def test_spot_divides_by_attenuation_tweak_squared(self):
        raw = {"light_type": "Projector", "bulb_radius_m": 0.2, "attenuation_tweak": 0.5, "outer_angle": 30.0}
        self.assertAlmostEqual(MODULE.power_per_intensity("SPOT", raw), 4 * math.pi ** 2 / 0.25)

    def test_area_power_is_pi_squared_plane_area_over_engine_radius_squared(self):
        raw = {"light_type": "Planar", "plane_width_m": 1.5, "plane_height_m": 0.25,
               "bulb_radius_m": 9.0, "attenuation_tweak": 1.0}
        rb_gpu = (1.5 + 0.25) / 4
        self.assertAlmostEqual(MODULE.power_per_intensity("AREA", raw), math.pi ** 2 * 1.5 * 0.25 / rb_gpu ** 2)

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
        spot = {**self.RAW, "light_type": "Projector", "outer_angle": 30.0}
        rb_gpu = 0.2 / math.tan(math.radians(30.0))
        self.assertEqual(MODULE.cycles_window("SPOT", spot), (rb_gpu, 1.0, 8.0))
        self.assertIsNone(MODULE.cycles_window("SPOT", {**self.RAW, "light_type": "Projector"}))
        self.assertIsNone(MODULE.cycles_window("SUN", self.RAW))
        self.assertIsNone(MODULE.cycles_window("AREA", {**self.RAW, "plane_width_m": 1.0, "plane_height_m": 1.0}))
        self.assertIsNone(MODULE.cycles_window("POINT", {**self.RAW, "light_type": "Ambient"}))
        self.assertIsNone(MODULE.cycles_window("POINT", {"light_type": "Omni"}))
        # The engine lights a zero or tiny bulb as 2 mm (rb_gpu = max(rb, 0.002)).
        self.assertEqual(MODULE.cycles_window("POINT", {**self.RAW, "bulb_radius_m": 0.0}), (0.002, 1.0, 8.0))
        self.assertIsNone(MODULE.cycles_window("POINT", {**self.RAW, "radius_m": 0.0}))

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

    def test_built_tree_reads_the_centre_distance_not_ray_length(self):
        # A large bulb (WOR-1611, synthetic values): Cycles samples a point on the bulb,
        # so Ray Length is shorter than the engine's centre distance length(surfaceToLightCenterCR).
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        fake_nodes.install(self)
        window = (10.0, 0.3, 80.0)
        strength = MODULE.build_window(fake_nodes.Tree("light"), window)
        shaded = (0.0, 0.0, -12.0)  # the lit point, lamp frame: 12 m from the centre
        turn = lambda v: (v[1], -v[0], v[2])  # a turned lamp: world -> object
        unturn = lambda v: (-v[1], v[0], v[2])
        for sample in ((0.0, 0.0, -10.0), (6.0, 0.0, -8.0), (0.0, 0.0, 0.0)):
            to_point = [shaded[i] - sample[i] for i in range(3)]
            d = math.sqrt(sum(c * c for c in to_point))
            context = fake_nodes.FakeContext(
                ray_length=d, object_coordinate=sample, world_to_object=turn,
                incoming=unturn(tuple(c / d for c in to_point)))
            got = fake_nodes.evaluate(strength, context)
            self.assertAlmostEqual(got, MODULE.window_strength(window, 12.0), places=6, msg=sample)

    def test_window_factor_turns_soft_falloff_off(self):
        # Blender's soft falloff dims a point light near its radius; the engine has none.
        fake_nodes, _, light = self._fake_light()
        light.use_soft_falloff = True
        MODULE.wire_light_strength(light, [MODULE.window_factor(light, (10.0, 0.3, 80.0))])
        self.assertFalse(light.use_soft_falloff)

    def _fake_light(self):
        import sys
        from types import SimpleNamespace
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        bpy = fake_nodes.install(self)
        return fake_nodes, bpy, SimpleNamespace(use_nodes=False, node_tree=fake_nodes.Tree("light"))

    def test_plain_lamp_gets_emission_driven_by_the_window(self):
        fake_nodes, _, light = self._fake_light()
        MODULE.wire_light_strength(light, [lambda tree: MODULE.build_window(tree, (0.2, 1.0, 8.0))])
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
        MODULE.wire_light_strength(light, [lambda tree: MODULE.build_window(tree, (0.2, 1.0, 8.0))])
        self.assertIn(gobo, light.node_tree.nodes)
        strength = gobo.inputs["Strength"].links[0].from_socket
        value = fake_nodes.evaluate(strength, fake_nodes.FakeContext(ray_length=7.2))
        self.assertAlmostEqual(value, 3.0 * 0.25, places=6)


class GoboProjectionTests(unittest.TestCase):
    """The projector gobo is looked up from the light's centre (WOR-1570). Values are synthetic."""

    SPOT = math.radians(95.0)

    def test_uv_is_the_centre_projection_over_the_cone(self):
        self.assertEqual(MODULE.gobo_uv((0.0, 0.0, -2.0), self.SPOT), (0.5, 0.5))
        edge = math.tan(self.SPOT / 2)
        u, v = MODULE.gobo_uv((edge * 3.0, 0.0, -3.0), self.SPOT)
        self.assertAlmostEqual(u, 1.0, places=6)
        self.assertAlmostEqual(v, 0.5, places=6)
        u, v = MODULE.gobo_uv((0.0, -edge, -1.0), self.SPOT)
        self.assertAlmostEqual(v, 0.0, places=6)

    def test_built_uv_follows_the_shaded_point_not_the_bulb_sample(self):
        from types import SimpleNamespace
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        fake_nodes.install(self)
        tree = fake_nodes.Tree("light")
        uv = MODULE.build_gobo_uv(tree, self.SPOT)
        shaded = (0.3, 0.64, -0.9)  # the lit point, lamp frame
        turn = lambda v: (v[1], -v[0], v[2])  # a turned lamp: world -> object
        unturn = lambda v: (-v[1], v[0], v[2])
        # Two samples on a 0.2 m bulb see the same point: the UV must not move.
        for sample in ((0.0, 0.0, 0.0), (0.2, 0.0, 0.0), (0.0, -0.14, 0.14)):
            to_point = [shaded[i] - sample[i] for i in range(3)]
            d = math.sqrt(sum(c * c for c in to_point))
            context = fake_nodes.FakeContext(
                ray_length=d, object_coordinate=sample, world_to_object=turn,
                incoming=unturn(tuple(c / d for c in to_point)))
            got = fake_nodes.evaluate(uv, context)
            want = MODULE.gobo_uv(shaded, self.SPOT)
            self.assertAlmostEqual(got[0], want[0], places=6, msg=sample)
            self.assertAlmostEqual(got[1], want[1], places=6, msg=sample)


class PlanarWindowTests(unittest.TestCase):
    """Planar lights fade at lightRadius too (WOR-1517 rule, add-on WOR-1533)."""

    RAW = {"light_type": "Planar", "plane_width_m": 1.0, "plane_height_m": 2.0, "radius_m": 5.0}

    def test_only_an_area_lamp_with_a_radius_gets_the_planar_window(self):
        self.assertEqual(MODULE.planar_window("AREA", self.RAW), 5.0)
        self.assertIsNone(MODULE.planar_window("POINT", {**self.RAW, "light_type": "Omni"}))
        self.assertIsNone(MODULE.planar_window("AREA", {**self.RAW, "radius_m": 0.0}))
        self.assertIsNone(MODULE.planar_window("AREA", {k: v for k, v in self.RAW.items() if k != "radius_m"}))

    def test_built_tree_is_the_forced_fade_squared(self):
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        fake_nodes.install(self)
        strength = MODULE.build_planar_window(fake_nodes.Tree("light"), 5.0)
        for d, want in ((1.0, 1.0), (4.0, 1.0), (4.5, 0.25), (5.0, 0.0), (6.0, 0.0)):
            value = fake_nodes.evaluate(strength, fake_nodes.FakeContext(ray_length=d))
            self.assertAlmostEqual(value, want, places=6, msg=d)


class PlanarConeTests(unittest.TestCase):
    """A Planar light's spot cone (WOR-2108): ``GetSpotAttenuation`` in ``TiledLight_ProcessLight``.

    The engine uploads ``spotInner = c + c(1 - c)`` and ``falloffWidth = c(1 - c)``,
    ``c = cos(FOV / 2)`` (``projectorParams.FOV``, exported as ``outer_angle``), and
    measures the angle from the closest point of the rectangle. Values are synthetic.
    """

    RAW = {"light_type": "Planar", "plane_width_m": 1.0, "plane_height_m": 0.5, "outer_angle": 40.0}

    def test_only_an_area_lamp_with_a_cone_angle_gets_the_cone(self):
        cone = MODULE.planar_cone("AREA", self.RAW)
        self.assertAlmostEqual(cone["cos_outer"], math.cos(math.radians(40.0)))
        self.assertEqual(cone["half_size"], (0.5, 0.25))
        self.assertIsNone(MODULE.planar_cone("SPOT", {**self.RAW, "light_type": "Projector"}))
        self.assertIsNone(MODULE.planar_cone("AREA", {**self.RAW, "outer_angle": None}))
        self.assertIsNone(MODULE.planar_cone("AREA", {k: v for k, v in self.RAW.items() if k != "plane_width_m"}))

    def test_factor_is_the_engine_spot_attenuation(self):
        cone = MODULE.planar_cone("AREA", self.RAW)
        c = math.cos(math.radians(40.0))
        inner, width = c + c * (1 - c), c * (1 - c)

        def at(degrees, distance=3.0):
            # Straight out from the rectangle's centre region (x, y inside the panel offset away).
            a = math.radians(degrees)
            return (distance * math.sin(a), 0.0, -distance * math.cos(a))

        self.assertAlmostEqual(MODULE.planar_cone_factor(cone, (0.0, 0.0, -2.0)), 1.0)
        self.assertEqual(MODULE.planar_cone_factor(cone, (0.0, 0.0, 2.0)), 0.0)  # behind the panel
        for degrees in (10.0, 25.0, 35.0, 39.0, 45.0):
            p = at(degrees, 50.0)  # far: the closest point is ~ the centre
            closest = (min(max(p[0], -0.5), 0.5), 0.0, 0.0)
            q = [p[i] - closest[i] for i in range(3)]
            cos_t = -q[2] / math.sqrt(sum(v * v for v in q))
            want = 1.0 - min(max((inner - cos_t) / width, 0.0), 1.0) ** 2
            self.assertAlmostEqual(MODULE.planar_cone_factor(cone, p), want, places=6, msg=degrees)
        # Zero from the outer angle on, measured from the closest point of the panel.
        self.assertEqual(MODULE.planar_cone_factor(cone, (0.5 + 2.0 * math.tan(math.radians(41.0)), 0.0, -2.0)), 0.0)
        self.assertGreater(MODULE.planar_cone_factor(cone, (0.5 + 2.0 * math.tan(math.radians(20.0)), 0.0, -2.0)), 0.99)

    def test_built_tree_evaluates_to_the_factor(self):
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        fake_nodes.install(self)
        cone = MODULE.planar_cone("AREA", self.RAW)
        factor = MODULE.build_planar_cone(fake_nodes.Tree("light"), cone)
        turn = lambda v: (v[1], -v[0], v[2])  # a turned lamp: world -> object
        unturn = lambda v: (-v[1], v[0], v[2])
        for shaded in ((0.0, 0.0, -2.0), (1.7, 0.2, -2.0), (2.1, -0.4, -1.5), (0.3, 3.0, -2.0), (0.0, 0.0, 1.0)):
            for sample in ((0.0, 0.0, 0.0), (0.5, -0.25, 0.0)):
                to_point = [shaded[i] - sample[i] for i in range(3)]
                d = math.sqrt(sum(c * c for c in to_point))
                context = fake_nodes.FakeContext(
                    ray_length=d, object_coordinate=sample, world_to_object=turn,
                    incoming=unturn(tuple(c / d for c in to_point)))
                got = fake_nodes.evaluate(factor, context)
                self.assertAlmostEqual(got, MODULE.planar_cone_factor(cone, shaded), places=6, msg=(shaded, sample))

    def test_cone_node_is_not_a_game_only_term(self):
        # The cone is the light's authored beam: it stays in Realistic (lamp_game_terms mutes by node name).
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        fake_nodes.install(self)
        tree = fake_nodes.Tree("light")
        MODULE.build_planar_cone(tree, MODULE.planar_cone("AREA", self.RAW))
        names = {n.name for n in tree.nodes}
        self.assertNotIn(MODULE.FADE_NODE, names)
        self.assertNotIn(MODULE.CLIP_BOX_NODE, names)


class ClipBoxTests(unittest.TestCase):
    """The light clip box (contract Light Records ``clip_box``, WOR-1517). Values are synthetic."""

    BOX = {"origin": [-1.0, -2.0, -0.5], "axes": [[2.0, 0.0, 0.0], [0.5, 4.0, 0.0], [0.0, 0.0, 1.0]],
           "fade_min": [0.1, 0.0, 0.2], "fade_max": [0.9, 1.0, 0.5]}

    @staticmethod
    def contract_factor(box, p):
        """The contract formula in the light's own frame (CryEngine axes)."""
        def det(c0, c1, c2):
            return (c0[0] * (c1[1] * c2[2] - c1[2] * c2[1]) - c1[0] * (c0[1] * c2[2] - c0[2] * c2[1])
                    + c2[0] * (c0[1] * c1[2] - c0[2] * c1[1]))

        # Cramer's rule for origin + sum_k u_k axes[k] = p.
        d = [p[i] - box["origin"][i] for i in range(3)]
        axes = box["axes"]
        whole = det(*axes)
        u = [det(*[d if j == k else axes[j] for j in range(3)]) / whole for k in range(3)]
        product = 1.0
        for k in range(3):
            fmin, fmax = box["fade_min"][k], box["fade_max"][k]
            low = min(max(u[k] / fmin, 0.0), 1.0) if fmin > 0 else float(u[k] > 0)
            high = min(max((1 - u[k]) / (1 - fmax), 0.0), 1.0) if fmax < 1 else float(u[k] < 1)
            product *= low * high
        return product * product

    #: A lamp turned against the light frame (rows of a rotation matrix, synthetic).
    TURN = ((0.0, 0.0, -1.0), (0.6, 0.8, 0.0), (0.8, -0.6, 0.0))

    def to_lamp(self, p):
        a = (p[0], -p[2], p[1])  # CryEngine -> Blender axes
        return tuple(sum(row[i] * a[i] for i in range(3)) for row in self.TURN)

    def test_factor_in_the_lamp_frame_is_the_contract_factor(self):
        box = MODULE.lamp_clip_box(self.BOX, self.TURN)
        for p in ((0.0, 0.0, -0.25), (0.9, 0.0, -0.25), (-0.9, 1.0, -0.25), (0.0, 0.0, 0.2),
                  (0.0, 0.0, 0.6), (1.5, 0.0, 0.0), (0.0, -2.5, 0.0), (0.0, 1.99, -0.4)):
            self.assertAlmostEqual(MODULE.clip_box_factor(box, self.to_lamp(p)),
                                   self.contract_factor(self.BOX, p), places=6, msg=p)
        self.assertEqual(MODULE.clip_box_factor(box, self.to_lamp((0.0, 0.0, -0.25))), 1.0)
        self.assertEqual(MODULE.clip_box_factor(box, self.to_lamp((1.5, 0.0, 0.0))), 0.0)

    def test_no_box_or_a_flat_box_gives_none(self):
        identity = ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))
        self.assertIsNone(MODULE.lamp_clip_box(None, identity))
        flat = {**self.BOX, "axes": [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 0.0]]}
        self.assertIsNone(MODULE.lamp_clip_box(flat, identity))

    def test_no_factor_leaves_the_light_tree_alone(self):
        from types import SimpleNamespace
        import sys
        sys.path.insert(0, str(Path(__file__).resolve().parent))
        import fake_nodes

        fake_nodes.install(self)
        light = SimpleNamespace(use_nodes=False, node_tree=fake_nodes.Tree("light"))
        MODULE.wire_light_strength(light, [])
        self.assertFalse(light.use_nodes)
        self.assertEqual(len(light.node_tree.nodes), 0)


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
