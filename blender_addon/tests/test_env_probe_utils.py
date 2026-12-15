"""Baked environment probe math (``runtime/env_probe_utils.py``) and its manifest record (WOR-1825).

Cube values here are synthetic (visibly arbitrary), not game data.
"""

from __future__ import annotations

import importlib
import math
import sys
import types
import unittest
from pathlib import Path

import numpy as np

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

from starbreaker_addon.manifest import EnvironmentProbeRecord, InteriorContainerRecord  # noqa: E402


def _load_utils():
    """The bpy-free module, under a stand-in package (``runtime/__init__`` imports bpy)."""
    package = types.ModuleType("sb_epu_runtime")
    package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime")]
    sys.modules["sb_epu_runtime"] = package
    return importlib.import_module("sb_epu_runtime.env_probe_utils")


epu = _load_utils()

PROBE = {
    "name": "Probe_Test",
    "position": [1.0, 2.0, 3.0],
    "rotation": [1.0, 0.0, 0.0, 0.0],
    "box_size_m": [4.0, 6.0, 2.0],
    "attenuation_falloff_max": 0.25,
    "active": True,
    "runtime": False,
    "active_state": "defaultState",
    "intensity": 1.75,
    "color": [0.5, 0.25, 0.125],
    "specular_multiplier": 1.0,
    "cubemap_source": "Data/x/probe_cm.dds",
    "specular_cube": "Data/x/probe_cm.exr",
    "diffuse_cube": "Data/x/probe_cm_diff.exr",
    "cube_layout": "dds_faces_stacked_y",
}


def _face_cube(size: int) -> np.ndarray:
    """Each face a distinct flat value: face f -> (f + 1) / 8 on every channel."""
    faces = np.zeros((6, size, size, 3))
    for face in range(6):
        faces[face] = (face + 1) / 8.0
    return faces


def _smooth_cube(size: int) -> np.ndarray:
    """A smooth, direction-dependent radiance (arbitrary): 1 + 0.5 d.x + 0.25 d.z^2 per channel."""
    dirs, _ = epu.cube_texel_directions(size)
    value = 1.0 + 0.5 * dirs[..., 0] + 0.25 * dirs[..., 2] ** 2
    return np.repeat(value[..., None], 3, axis=-1)


def _lambert(dirs: np.ndarray, radiance: np.ndarray, solid_angle: np.ndarray, normal) -> np.ndarray:
    weight = np.maximum(dirs.reshape(-1, 3) @ np.asarray(normal, float), 0.0) * solid_angle.reshape(-1)
    return (radiance.reshape(-1, 3) * weight[:, None]).sum(0) / math.pi


class ManifestTests(unittest.TestCase):
    def test_interior_reads_environment_probes(self) -> None:
        interior = InteriorContainerRecord.from_value({"name": "int", "environment_probes": [PROBE]})
        (probe,) = interior.environment_probes
        self.assertEqual(probe.box_size_m, (4.0, 6.0, 2.0))
        self.assertEqual(probe.rotation, (1.0, 0.0, 0.0, 0.0))
        self.assertEqual(probe.intensity, 1.75)
        self.assertEqual(probe.color, (0.5, 0.25, 0.125))
        self.assertEqual(probe.specular_cube, "Data/x/probe_cm.exr")
        self.assertFalse(probe.runtime)

    def test_older_export_has_no_probes(self) -> None:
        self.assertEqual(InteriorContainerRecord.from_value({"name": "int"}).environment_probes, [])


class SkipReasonTests(unittest.TestCase):
    def _probe(self, **changes) -> EnvironmentProbeRecord:
        return EnvironmentProbeRecord.from_value({**PROBE, **changes})

    def test_baked_probe_draws(self) -> None:
        self.assertIsNone(epu.probe_skip_reason(self._probe()))

    def test_runtime_and_cubeless_probes_keep_cycles_bounce(self) -> None:
        self.assertEqual(epu.probe_skip_reason(self._probe(runtime=True)), "runtime_capture")
        self.assertEqual(epu.probe_skip_reason(self._probe(specular_cube=None, cubemap_source=None)), "no_specular_cube")
        self.assertEqual(epu.probe_skip_reason(self._probe(active=False)), "inactive")
        self.assertEqual(epu.probe_skip_reason(self._probe(cube_layout="other")), "cube_layout_unknown:other")
        self.assertEqual(epu.probe_skip_reason(self._probe(box_size_m=[1.0, 0.0, 1.0])), "empty_box")


class CubeTests(unittest.TestCase):
    def test_stacked_layout_is_face_major(self) -> None:
        stacked = np.concatenate([np.full((4, 4, 3), face, float) for face in range(6)], axis=0)
        faces = epu.faces_from_stacked(stacked)
        self.assertEqual(faces.shape, (6, 4, 4, 3))
        self.assertTrue(all((faces[face] == face).all() for face in range(6)))
        with self.assertRaises(ValueError):
            epu.faces_from_stacked(np.zeros((8, 4, 3)))

    def test_solid_angles_cover_the_sphere(self) -> None:
        _, solid_angle = epu.cube_texel_directions(32)
        self.assertAlmostEqual(solid_angle.sum() / (4.0 * math.pi), 1.0, places=3)

    def test_nearest_sample_returns_each_texel(self) -> None:
        size = 8
        dirs, _ = epu.cube_texel_directions(size)
        faces = np.arange(6 * size * size * 3, dtype=float).reshape(6, size, size, 3)
        np.testing.assert_array_equal(epu.sample_cube_nearest(faces, dirs), faces)

    def test_d3d_face_orientation(self) -> None:
        dirs, _ = epu.cube_texel_directions(2)
        # Face +X, top-left texel: looking down +X, image left = +Z, image up = +Y.
        self.assertGreater(dirs[0, 0, 0, 2], 0.0)
        self.assertGreater(dirs[0, 0, 0, 1], 0.0)
        # Face +Z, top-left texel: image left = -X, image up = +Y.
        self.assertLess(dirs[4, 0, 0, 0], 0.0)
        self.assertGreater(dirs[4, 0, 0, 1], 0.0)


class EquirectTests(unittest.TestCase):
    def test_constant_cube_stays_constant(self) -> None:
        image = epu.cube_to_equirect(np.full((6, 16, 16, 3), 0.375), 64, 32, "probe_axes")
        np.testing.assert_allclose(image, 0.375)

    def test_pixel_order_is_blender_environment_mapping(self) -> None:
        dirs = epu.equirect_directions(8, 4)
        # Column centre u = 0.5 looks down +X; row 0 is the bottom (looking down).
        np.testing.assert_allclose(epu.equirect_directions(1, 1)[0, 0], (1.0, 0.0, 0.0), atol=1e-12)
        self.assertLess(dirs[0, 0, 2], 0.0)
        self.assertGreater(dirs[-1, 0, 2], 0.0)
        # u = 0.25 looks down +Y.
        quarter = epu.equirect_directions(4, 2)[1, 0]
        self.assertGreater(quarter[1], abs(quarter[0]))

    def test_conventions_route_faces(self) -> None:
        faces = _face_cube(16)
        width, height = 64, 32
        up_row, mid_row = height - 1, height // 2
        plus_x_col = width // 2  # u = 0.5 + half a pixel: +X (y slightly negative)
        for convention, up_face in (("probe_axes", 4), ("y_up", 2)):
            image = epu.cube_to_equirect(faces, width, height, convention)
            self.assertAlmostEqual(image[up_row, 0, 0], (up_face + 1) / 8.0, msg=convention)
            self.assertAlmostEqual(image[mid_row, plus_x_col, 0], 1 / 8.0, msg=convention)

    def test_default_reads_the_cube_in_probe_axes(self) -> None:
        # WOR-1903: Cycles views at the Clipper's probe centres match the cube read with
        # probe_axes (corr 0.44 / 0.48; y_up 0.06 / -0.09). constants.py imports mathutils: parse it.
        import ast
        tree = ast.parse((ADDON_ROOT / "starbreaker_addon/runtime/constants.py").read_text(encoding="utf-8"))
        values = {node.targets[0].id: node.value.value for node in tree.body
                  if isinstance(node, ast.Assign) and isinstance(node.targets[0], ast.Name)
                  and isinstance(node.value, ast.Constant)}
        self.assertEqual(values["ENV_PROBE_CUBE_CONVENTION"], "probe_axes")

    def test_lambert_integral_survives_the_bake(self) -> None:
        cube = _smooth_cube(32)
        dirs, solid_angle = epu.cube_texel_directions(32)
        width, height = 64, 32
        image = epu.cube_to_equirect(cube, width, height, "probe_axes")
        pix_dirs = epu.equirect_directions(width, height)
        elevation = (np.arange(height) + 0.5) / height * math.pi - math.pi / 2
        pix_solid = np.repeat((2 * math.pi / width) * (math.pi / height) * np.cos(elevation)[:, None], width, axis=1)
        for normal in ((1, 0, 0), (-1, 0, 0), (0, 0, 1), (0, 1, 0), (0.6, 0, 0.8)):
            want = _lambert(dirs, cube, solid_angle, normal)
            got = _lambert(pix_dirs, image, pix_solid, normal)
            np.testing.assert_allclose(got, want, rtol=0.02, err_msg=str(normal))


class BoxTests(unittest.TestCase):
    def test_rotated_box_aabb(self) -> None:
        # 90 degrees about Y: box x extent -> world z.
        world = [[0, 0, 1, 10], [0, 1, 0, 0], [-1, 0, 0, 0], [0, 0, 0, 1]]
        lo, hi = epu.box_world_aabb(world, (4.0, 6.0, 2.0))
        np.testing.assert_allclose(lo, (9.0, -3.0, -2.0))
        np.testing.assert_allclose(hi, (11.0, 3.0, 2.0))
        self.assertTrue(epu.aabbs_overlap(lo, hi, (10.5, 0, 0), (12, 1, 1)))
        self.assertFalse(epu.aabbs_overlap(lo, hi, (11.5, 0, 0), (12, 1, 1)))

    def test_aabb_inside(self) -> None:
        box = ((0, 0, 0), (4, 4, 4))
        self.assertTrue(epu.aabb_inside((1, 1, 1), (2, 2, 2), *box))
        self.assertTrue(epu.aabb_inside((0, 0, 0), (4, 4, 4), *box))  # faces may touch
        self.assertFalse(epu.aabb_inside((1, 1, 1), (5, 2, 2), *box))  # reaches out of it
        self.assertFalse(epu.aabb_inside((-10, -10, -10), (10, 10, 10), *box))  # spans it (a hull)


class WeightTests(unittest.TestCase):
    """``TiledLight_ProcessEnvProbe``'s weight (WOR-1828). Falloff values are synthetic."""

    def test_attenuation_centre_edges_and_outside(self) -> None:
        att = epu.probe_attenuation([[0, 0, 0], [1, 0, 0], [0.999, 0.999, 0.999], [1.2, 0, 0], [1.5, 1.5, 0]], 0.25)
        # The corner keeps a trace: the engine's cross term is 0.333, not 1/3.
        np.testing.assert_allclose(att, [1.0, 0.0, 0.0, 0.0, 0.0], atol=1e-4)

    def test_attenuation_is_the_smoothstep_of_one_minus_sphere_radius_squared(self) -> None:
        # On an axis MapCubeToSphere is the identity: f = 1 - x², then smoothstep(f / falloff).
        for x, falloff in ((0.5, 0.5), (0.8, 0.5), (0.9, 0.25), (0.3, 0.0)):
            f = 1.0 - x * x
            if falloff > 0:
                t = min(f / falloff, 1.0)
                want = t * t * (3 - 2 * t)
            else:
                want = 1.0
            self.assertAlmostEqual(float(epu.probe_attenuation([x, 0, 0], falloff)), want, places=6)
            self.assertAlmostEqual(float(epu.probe_attenuation([0, 0, -x], falloff)), want, places=6)

    def test_corner_direction_uses_the_cross_term(self) -> None:
        c = np.array([0.5, 0.5, 0.5])
        b = 0.25
        s2 = 3 * 0.25 * (1 - b + epu.CUBE_TO_SPHERE_CROSS * b * b)
        self.assertAlmostEqual(float(epu.probe_attenuation(c, 1.0)), (1 - s2) ** 2 * (3 - 2 * (1 - s2)), places=6)

    def test_blend_weights_give_the_first_probe_precedence(self) -> None:
        w = epu.blend_weights([0.75, 1.0, 0.5])
        np.testing.assert_allclose(w, [0.75, 0.25, 0.0])
        w = epu.blend_weights([0.0, 0.4, 0.5])
        np.testing.assert_allclose(w, [0.0, 0.4, 0.3])

    def test_order_priority_then_smaller_box(self) -> None:
        def probe(priority, size, is_global=False):
            return types.SimpleNamespace(sort_priority=priority, box_size_m=size, is_global=is_global)
        probes = {"big": probe(0, (8, 8, 8)), "small": probe(0, (2, 2, 2)), "first": probe(1, (9, 9, 9)),
                  "global": probe(5, (1, 1, 1), True)}
        order = sorted(probes, key=lambda name: epu.probe_order_key(probes[name]))
        self.assertEqual(order, ["first", "small", "big", "global"])

    def test_record_reads_sort_priority(self) -> None:
        record = EnvironmentProbeRecord.from_value({"name": "p", "sort_priority": 3})
        self.assertEqual(record.sort_priority, 3)
        self.assertEqual(EnvironmentProbeRecord.from_value({"name": "p"}).sort_priority, 0)
        self.assertTrue(EnvironmentProbeRecord.from_value({"name": "p", "global": True}).is_global)


class AmbientLightTests(unittest.TestCase):
    """Engine Ambient light on the probe term (WOR-1859). Colours are synthetic."""

    def test_gain_is_one_at_and_past_the_radius(self) -> None:
        np.testing.assert_allclose(epu.ambient_light_gain((3.0, 0.5, 2.0), 2.0, 2.0, 1.0), [1, 1, 1])
        np.testing.assert_allclose(epu.ambient_light_gain((3.0, 0.5, 2.0), 2.0, 5.0, 1.0), [1, 1, 1])

    def test_gain_is_the_colour_at_the_centre(self) -> None:
        np.testing.assert_allclose(epu.ambient_light_gain((3.0, 0.5, 2.0), 2.0, 0.0, 1.0), [3.0, 0.5, 2.0])

    def test_attenuation_is_one_minus_distance_ratio_squared_squared(self) -> None:
        w = (1.0 - 0.5 ** 2) ** 2
        np.testing.assert_allclose(epu.ambient_light_gain((5.0, 5.0, 5.0), 2.0, 1.0, 1.0), [1 + 4 * w] * 3)

    def test_direction_factor_only_on_channels_above_one(self) -> None:
        # HLSL ``C > 1 ? NdotL : 1`` selects per channel.
        gain = epu.ambient_light_gain((3.0, 0.5, 1.0), 2.0, 0.0, 0.25)
        np.testing.assert_allclose(gain, [1 + 2 * 0.25, 0.5, 1.0])

    def test_ray_direction_scale_is_the_cosine_lobe_normalisation(self) -> None:
        # Mean of max(0, ω·n) over cosine-distributed ω around n is 2/3: K · 2/3 = NdotL = 1.
        rng = np.random.default_rng(3)
        u = rng.random(200_000)
        mean = np.mean(np.sqrt(1.0 - u))  # cos θ of a cosine-lobe sample
        self.assertAlmostEqual(epu.AMBIENT_RAY_DIRECTION_SCALE * mean, 1.0, places=2)

    def test_light_reaches_box(self) -> None:
        low, high = np.array([0.0, 0.0, 0.0]), np.array([1.0, 1.0, 1.0])
        self.assertTrue(epu.ambient_light_reaches_box((1.5, 0.5, 0.5), 0.6, low, high))
        self.assertFalse(epu.ambient_light_reaches_box((2.5, 0.5, 0.5), 0.6, low, high))


if __name__ == "__main__":
    unittest.main()
