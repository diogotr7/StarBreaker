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


if __name__ == "__main__":
    unittest.main()
