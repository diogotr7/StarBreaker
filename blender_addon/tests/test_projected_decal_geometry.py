"""Decal geometry of a projector (``runtime/projected_decal_geometry.py``), bpy-free (WOR-1630).

A projected decal is drawn on its own mesh: the receiver faces clipped to the projector box,
lifted off the receiver by its draw layer. All values are synthetic.
"""

from __future__ import annotations

import importlib
import sys
import types
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]


def _load():
    package = types.ModuleType("sb_pdg_runtime")
    package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime")]
    sys.modules["sb_pdg_runtime"] = package
    return (importlib.import_module("sb_pdg_runtime.projected_decal_geometry"),
            importlib.import_module("sb_pdg_runtime.projected_decal_utils"))


pdg, pdu = _load()


def box(x: float, y: float = 0.0, z: float = 0.0, half: float = 1.0):
    return pdu.mat_mul(pdu.translation((x, y, z)), pdu.uniform_scale(half))


def point(weights, points):
    return tuple(sum(w * points[i][axis] for i, w in weights.items()) for axis in range(3))


class ClipTests(unittest.TestCase):
    def test_face_inside_the_box_is_kept_whole(self) -> None:
        square = [(-0.5, -0.5, 0.0), (0.5, -0.5, 0.0), (0.5, 0.5, 0.0), (-0.5, 0.5, 0.0)]
        self.assertEqual(pdg.clip_to_box(square), [{0: 1.0}, {1: 1.0}, {2: 1.0}, {3: 1.0}])

    def test_face_outside_the_box_is_dropped(self) -> None:
        far = [(2.0, 0.0, 0.0), (3.0, 0.0, 0.0), (3.0, 1.0, 0.0)]
        self.assertTrue(pdg.outside_box(far))
        self.assertEqual(pdg.clip_to_box(far), [])

    def test_a_large_face_through_the_box_is_cut_to_the_box(self) -> None:
        """A wall face much larger than the box: no corner inside, the cut is the box section."""
        wall = [(-10.0, -10.0, 0.2), (10.0, -10.0, 0.2), (10.0, 10.0, 0.2), (-10.0, 10.0, 0.2)]
        self.assertFalse(pdg.outside_box(wall))
        cut = [point(w, wall) for w in pdg.clip_to_box(wall)]
        self.assertEqual(len(cut), 4)
        for corner in cut:
            self.assertAlmostEqual(abs(corner[0]), 1.0)
            self.assertAlmostEqual(abs(corner[1]), 1.0)
            self.assertAlmostEqual(corner[2], 0.2)

    def test_weights_interpolate_any_corner_value(self) -> None:
        """Each cut corner is a weighted sum of the source corners: UVs and colours follow."""
        tri = [(0.0, 0.0, 0.0), (4.0, 0.0, 0.0), (0.0, 0.5, 0.0)]
        uvs = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 1.0, 0.0)]
        cut = pdg.clip_to_box(tri)
        for weights in cut:
            self.assertAlmostEqual(sum(weights.values()), 1.0)
            position = point(weights, tri)
            self.assertLessEqual(position[0], 1.0 + 1e-9)
            uv = point(weights, uvs)
            self.assertAlmostEqual(uv[0], position[0] / 4.0)  # u runs with x on this triangle
            self.assertAlmostEqual(uv[1], position[1] / 0.5)

    def test_face_beside_the_box_with_spanning_bounds_is_dropped(self) -> None:
        """Corners on different sides, no single plane separates them, the face misses the box."""
        tri = [(1.5, -3.0, 0.0), (1.5, 3.0, 0.0), (3.0, 0.0, 0.0)]
        self.assertTrue(pdg.outside_box(tri))
        diagonal = [(0.0, 2.5, 0.0), (2.5, 0.0, 0.0), (2.5, 2.5, 0.0)]
        self.assertFalse(pdg.outside_box(diagonal))  # the cheap test cannot tell: the clip does
        self.assertEqual(pdg.clip_to_box(diagonal), [])


class LayerTests(unittest.TestCase):
    def test_lone_projectors_are_on_the_first_layer_with_themselves_only(self) -> None:
        layers = pdg.decal_layers([box(0.0), box(5.0), None], limit=16)
        self.assertEqual([(l.chain, l.depth, l.dropped) for l in layers[:2]], [((0,), 1, 0), ((1,), 1, 0)])
        self.assertIsNone(layers[2])

    def test_a_later_overlapping_projector_draws_above_and_composes_the_earlier(self) -> None:
        """scene.json order is the draw order: the later mesh is on top and holds both decals."""
        layers = pdg.decal_layers([box(0.0), box(1.5)], limit=16)
        self.assertEqual((layers[1].chain, layers[1].depth), ((0, 1), 2))

    def test_depth_is_above_every_overlapping_earlier_layer(self) -> None:
        """0 and 1 overlap, 1 and 2 overlap, 0 and 2 do not: 2 still draws above 1."""
        layers = pdg.decal_layers([box(0.0), box(1.5), box(3.0)], limit=16)
        self.assertEqual([(l.chain, l.depth) for l in layers], [((0,), 1), ((0, 1), 2), ((1, 2), 3)])

    def test_a_chain_past_the_limit_keeps_the_nearest_earlier_projectors(self) -> None:
        layers = pdg.decal_layers([box(0.0)] * 5, limit=3)
        self.assertEqual((layers[4].chain, layers[4].depth, layers[4].dropped), ((2, 3, 4), 5, 2))
        self.assertEqual(layers[2].dropped, 0)

    def test_lower_overlaps_match_the_overlapping_set(self) -> None:
        frames = [box(0.0), box(1.5), box(9.0), None, box(0.0, 1.5)]
        lower = pdu.lower_overlaps(frames)
        self.assertEqual(lower, [[], [0], [], [], [0, 1]])
        self.assertEqual(pdu.overlapping_projectors(frames), {0, 1, 4})


if __name__ == "__main__":
    unittest.main()
