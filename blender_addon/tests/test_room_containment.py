"""Room-volume point containment: the same cases as the exporter's ``room_containment.rs`` tests."""
import importlib.util
from pathlib import Path
import unittest

import numpy as np

PATH = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime/room_containment.py"
SPEC = importlib.util.spec_from_file_location("room_containment_under_test", PATH)
rc = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(rc)

IDENTITY = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]


def _quad(a, b, c, d):
    return [[a, b, c], [a, c, d]]


def _open_cube():
    return (_quad([0, 0, 0], [1, 0, 0], [1, 1, 0], [0, 1, 0]) + _quad([0, 0, 0], [0, 1, 0], [0, 1, 1], [0, 0, 1])
            + _quad([1, 0, 0], [1, 1, 0], [1, 1, 1], [1, 0, 1]) + _quad([0, 0, 0], [1, 0, 0], [1, 0, 1], [0, 0, 1])
            + _quad([0, 1, 0], [1, 1, 0], [1, 1, 1], [0, 1, 1]))


def _soup(triangles):
    return {"kind": "trimesh", "transform": IDENTITY, "vertices": [v for t in triangles for v in t], "room": "r"}


def _split_top():
    return _soup(_open_cube() + [[[0, 0, 1], [1, 0, 1], [1, 1, 1]], [[0, 0, 1], [1, 1, 1], [0, 1, 1]]])


def _fan_top():
    rim = [[0, 0, 1], [1, 0, 1], [1, 1, 1], [0, 1, 1]]
    return _soup(_open_cube() + [[rim[i], rim[(i + 1) % 4], [0.5, 0.5, 1]] for i in range(4)])


class RoomContainmentTests(unittest.TestCase):
    def test_interior_lattice_is_inside_whichever_edge_or_vertex_a_ray_meets(self):
        steps = [k / 8 for k in range(1, 8)]
        points = np.array([[x, y, z] for x in steps for y in steps for z in steps])
        for volume in (_split_top(), _fan_top()):
            self.assertTrue(rc.segment_contains(volume, points).all())

    def test_exterior_points_are_outside_along_walls_edges_and_corners(self):
        values = [-0.5, 0.0, 0.25, 0.5, 1.0, 1.5]
        points = np.array([[x, y, z] for x in values for y in values for z in (-1.0, -0.125, 1.125, 2.0)])
        for volume in (_split_top(), _fan_top()):
            self.assertFalse(rc.segment_contains(volume, points).any())

    def test_box_and_prism_through_the_segment_transform(self):
        moved = [row[:] for row in IDENTITY]
        moved[3] = [10.0, 0.0, 0.0, 1.0]  # column-major: translation in the last column
        box = {"kind": "box", "transform": moved, "box_min": [-1, -1, -1], "box_max": [1, 1, 1]}
        prism = {"kind": "prism", "transform": moved, "points": [[0, 0, 2], [2, 0, 2], [0, 2, 2]], "height": 1.0}
        points = np.array([[10.5, 0, 0], [0.5, 0, 0], [10.5, 0.5, 2.5], [11.5, 1.5, 2.5], [10.5, 0.5, 3.5]])
        self.assertEqual(rc.segment_contains(box, points).tolist(), [True, False, False, False, False])
        self.assertEqual(rc.segment_contains(prism, points).tolist(), [False, False, True, False, False])

    def test_first_segment_in_record_order_wins(self):
        big = {"kind": "box", "transform": IDENTITY, "box_min": [-5, -5, -5], "box_max": [5, 5, 5]}
        small = {"kind": "box", "transform": IDENTITY, "box_min": [0, 0, 0], "box_max": [1, 1, 1]}
        points = np.array([[0.5, 0.5, 0.5], [3, 3, 3], [9, 9, 9]])
        self.assertEqual(rc.room_index_of_points([small, big], points).tolist(), [0, 1, -1])


if __name__ == "__main__":
    unittest.main()
