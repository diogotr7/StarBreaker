"""Host values under a relief-only POM decal face (WOR-1388, bpy-free).

A relief POM decal face shades as its host's material, so its corners need the host's
corner values (UVs, colour) at the decal corner positions. The decal corners lie in the
host plane but can sit outside the one host triangle picked for the face, so the weights
extrapolate rather than clamp.
"""

from __future__ import annotations

import unittest

import test_decal_offset  # noqa: F401  (sets up the stub modules)
from starbreaker_addon.runtime.relief_pom_host import (
    host_corner_values,
    plane_barycentric,
)

# Synthetic geometry: a right triangle in the z = 2 plane.
A, B, C = (0.0, 0.0, 2.0), (4.0, 0.0, 2.0), (0.0, 2.0, 2.0)


class PlaneBarycentricTests(unittest.TestCase):
    def assertWeights(self, got, want):
        for g, w in zip(got, want):
            self.assertAlmostEqual(g, w, places=9)

    def test_vertices_get_unit_weights(self):
        self.assertWeights(plane_barycentric(A, A, B, C), (1.0, 0.0, 0.0))
        self.assertWeights(plane_barycentric(B, A, B, C), (0.0, 1.0, 0.0))
        self.assertWeights(plane_barycentric(C, A, B, C), (0.0, 0.0, 1.0))

    def test_point_outside_extrapolates(self):
        # Beyond B along AB: weight of A goes negative, weights still sum to 1.
        self.assertWeights(plane_barycentric((6.0, 0.0, 2.0), A, B, C), (-0.5, 1.5, 0.0))

    def test_point_off_plane_projects(self):
        # A decal sits a hair above its host: the offset along the normal is ignored.
        self.assertWeights(plane_barycentric((2.0, 1.0, 2.01), A, B, C), (0.0, 0.5, 0.5))

    def test_degenerate_triangle_is_refused(self):
        with self.assertRaises(ValueError):
            plane_barycentric(A, A, B, (8.0, 0.0, 2.0))


class HostCornerValuesTests(unittest.TestCase):
    def test_linear_attribute_is_reproduced(self):
        # Host UV = (x / 4, y / 2): any decal corner in the plane reads its own (x / 4, y / 2).
        host_uv = ((0.0, 0.0), (1.0, 0.0), (0.0, 1.0))
        corners = ((1.0, 0.5, 2.0), (5.0, 3.0, 2.0))
        got = host_corner_values(corners, (A, B, C), host_uv)
        self.assertEqual(len(got), 2)
        for (x, y, _), value in zip(corners, got):
            self.assertAlmostEqual(value[0], x / 4.0)
            self.assertAlmostEqual(value[1], y / 2.0)

    def test_any_component_count(self):
        host_colour = ((1.0, 0.0, 0.0, 1.0), (0.0, 1.0, 0.0, 1.0), (0.0, 0.0, 1.0, 0.5))
        (value,) = host_corner_values(((2.0, 1.0, 2.0),), (A, B, C), host_colour)
        for g, w in zip(value, (0.0, 0.5, 0.5, 0.75)):
            self.assertAlmostEqual(g, w)


if __name__ == "__main__":
    unittest.main()
