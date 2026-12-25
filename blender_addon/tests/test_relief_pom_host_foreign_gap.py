"""The decal-to-host gap of a face reaches its corners (WOR-3706). bpy-free.

The cut along a host border accepts a border within the face's gap. On the Ares engine the
border met the face near its corners, where the gap was a few micrometres larger than at the
sample points a little inside them, so the face stayed whole: a white tooth on the plate edge.
"""

from __future__ import annotations

import unittest
from types import SimpleNamespace

import test_decal_offset  # noqa: F401  (sets up the stub modules)
from starbreaker_addon.runtime.importer import relief_pom_host_foreign as foreign


class Vec(tuple):
    def __add__(self, other):
        return Vec(a + b for a, b in zip(self, other))

    def __sub__(self, other):
        return Vec(a - b for a, b in zip(self, other))

    def __neg__(self):
        return self * -1.0

    def __mul__(self, factor):
        return Vec(a * factor for a in self)

    def dot(self, other):
        return sum(a * b for a, b in zip(self, other))

    def lerp(self, other, part):
        return self + (other - self) * part


class Identity:
    def __matmul__(self, point):
        return point

    def to_scale(self):
        return (1.0, 1.0, 1.0)


class SlopedHosts:
    """A host surface under the decal (z 0), ``gap(x)`` below it. Triangle 0 is another object's,
    up to x 2; triangle 1 is a second host after it; triangle 2 lies past ``end``."""

    def __init__(self, gap, end=10.0):
        self.gap, self.end = gap, end

    def ray_cast(self, start, direction, reach):
        depth = start[2] + self.gap(start[0])
        if direction[2] > 0.0 or depth > reach:
            return None, None, None, None
        index = 2 if start[0] > self.end else int(start[0] > 2.0)
        return start + direction * depth, Vec((0.0, 0.0, 1.0)), index, depth


OWNERS = [(1, 0, 0), (1, 1, 1), (2, 0, 0)]  # (object number, loop triangle, slot)
CORNERS = [Vec((0.0, 0.0, 0.0)), Vec((3.0, 0.0, 0.0)), Vec((0.0, 3.0, 0.0))]


class GapTests(unittest.TestCase):
    def across(self, tree):
        mesh = SimpleNamespace(
            vertices=[SimpleNamespace(co=co) for co in CORNERS], polygons=[SimpleNamespace(vertices=(0, 1, 2))]
        )
        obj = SimpleNamespace(data=mesh, matrix_world=Identity())
        rays = [(0, Vec((1.0, 1.0, 0.0)), Vec((0.0, 0.0, 1.0)), 3.0, 0.0)]
        original, foreign._face_rays = foreign._face_rays, lambda _obj, _faces: rays
        try:
            return foreign._faces_across_others(tree, OWNERS, obj, 0, [0])
        finally:
            foreign._face_rays = original

    def test_the_gap_is_that_of_the_corner_not_of_a_point_inside_it(self) -> None:
        # The largest gap is at the corner x 3: 0.4. At the sample point (x 2.8) it is 0.38.
        others, gap = self.across(SlopedHosts(lambda x: 0.1 + 0.1 * x))[0]
        self.assertEqual(others, {1})
        self.assertAlmostEqual(gap, 0.4, delta=1e-4 * 3.0)  # the tolerance of the cut

    def test_a_host_that_only_the_corner_meets_does_not_count(self) -> None:
        # Past x 2.9 a third object lies 2 under the decal: not a host of this face.
        tree = SlopedHosts(lambda x: 2.0 if x > 2.9 else 0.1, end=2.9)
        others, gap = self.across(tree)[0]
        self.assertEqual(others, {1})
        self.assertAlmostEqual(gap, 0.1)


if __name__ == "__main__":
    unittest.main()
