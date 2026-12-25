"""Which faces of a relief stamp would close a hole with a host clone (WOR-3766). No Blender."""

from __future__ import annotations

import unittest

import test_decal_offset  # noqa: F401  (sets up the stub modules)
from starbreaker_addon.runtime.importer.relief_pom_host_foreign_cover import MIN_HIDDEN_SHARE
from starbreaker_addon.runtime.importer.relief_pom_host_foreign_hole import Sample, hole_faces, mounted_on

#: The decal offset lifts the stamp 1 mm; a decal lies at most 5 mm over its surface.
LIFT, LARGEST = 0.001, 0.005
HULL, OTHER = ("hull", "paint"), ("other", "metal")


def stamp(*squares):
    """One face per square, each a list of (part of the square, depth, (object, material))."""
    return [Sample(face, part, depth, *surface) for face, square in enumerate(squares) for part, depth, surface in square]


def closed(*squares, mounted=("other", "low")):
    """``mounted``: the objects of items mounted on the item of the stamp."""
    return hole_faces(stamp(*squares), mounted, LIFT, LARGEST, MIN_HIDDEN_SHARE)


ON_HULL = [(1.0, 0.001, HULL)]
OVER_THRUSTER = [(1.0, 0.019, OTHER)]


class HoleFaceTests(unittest.TestCase):
    def test_the_part_over_a_thruster_in_a_hole_closes_it(self) -> None:
        self.assertEqual(closed(*[ON_HULL] * 8, *[OVER_THRUSTER] * 2), {8, 9})

    def test_a_deep_part_of_the_stamps_own_item_is_no_hole(self) -> None:
        # The Galaxy: the damage mesh 13 mm under the hull panels is in the ship's own file, so the
        # stamp was made over it. Without the clone its bolts were black.
        self.assertEqual(closed(*[ON_HULL] * 8, *[OVER_THRUSTER] * 2, mounted=()), set())

    def test_the_rim_of_the_thruster_does_not_fill_the_hole(self) -> None:
        rim = [(0.05, 0.004, OTHER), (0.95, 0.019, OTHER)]  # 1 cm of a 2 m stamp
        self.assertEqual(closed(*[ON_HULL] * 8, rim, OVER_THRUSTER), {8, 9})

    def test_a_stamp_that_floats_over_a_closed_hull_closes_no_hole(self) -> None:
        floats = [(1.0, 0.012, HULL)]
        trim = [(0.15, 0.001, OTHER), (0.85, 0.012, HULL)]  # 3 cm of a 2 m stamp
        for name, last in {"alone": floats, "a small trim": trim, "a large trim": [(1.0, 0.001, OTHER)]}.items():
            with self.subTest(name):
                self.assertEqual(closed(*[floats] * 9, last), set())

    def test_a_hull_that_curves_away_from_the_stamp_is_closed(self) -> None:
        self.assertEqual(closed(*[ON_HULL] * 6, *[[(1.0, 0.014, HULL)]] * 4), set())
        # Also when the stamp lies on a trim most of the way, and on the hull for a real part of it.
        trim = [(1.0, 0.001, OTHER)]
        self.assertEqual(closed(*[trim] * 6, ON_HULL, *[[(1.0, 0.014, HULL)]] * 3), set())

    def test_a_part_above_the_drawn_stamp_does_not_carry_it(self) -> None:
        above = [(1.0, -0.05, OTHER)]
        self.assertEqual(closed(*[[(1.0, 0.012, HULL)]] * 4, *[above] * 6), set())

    def test_a_surface_the_offset_lifts_the_stamp_over_carries_it(self) -> None:
        self.assertEqual(closed(*[[(1.0, -0.0008, HULL)]] * 8, *[OVER_THRUSTER] * 2), {8, 9})

    def test_two_closed_panels_at_two_depths_close_no_hole(self) -> None:
        low, high = [(1.0, 0.012, ("low", "red"))], [(1.0, 0.003, ("high", "paint"))]
        self.assertEqual(closed(*[high] * 5, *[low] * 5), set())
        # The same paint on both: a copy of it looks the same on either.
        low = [(1.0, 0.012, ("low", "paint"))]
        self.assertEqual(closed(*[high] * 7, *[low] * 3), set())

    def test_a_trim_in_the_metal_of_the_thruster_does_not_fill_the_hole(self) -> None:
        trim = [(1.0, 0.001, ("trim", "metal"))]
        self.assertEqual(closed(*[ON_HULL] * 7, trim, *[OVER_THRUSTER] * 2), {8, 9})

    def test_a_face_that_only_touches_the_hole_keeps_its_clone(self) -> None:
        rim = [(0.98, 0.001, HULL), (0.02, 0.019, OTHER)]
        self.assertEqual(closed(*[ON_HULL] * 8, rim, OVER_THRUSTER), {9})

    def test_relief_over_nothing_counts_as_relief(self) -> None:
        void = (0.98, float("inf"), (None, None))
        self.assertEqual(closed(*[ON_HULL] * 8, [void, (0.02, 0.019, OTHER)]), set())
        self.assertEqual(closed(), set())


class MountedOnTests(unittest.TestCase):
    #: The items of each object, its own first: hull, hull, turret, gun on the turret, thruster.
    ITEMS = [(), (), ("turret",), ("gun", "turret"), ("thruster",)]

    def test_the_items_on_the_ship(self) -> None:
        self.assertEqual(mounted_on(self.ITEMS, 0), {2, 3, 4})

    def test_the_items_on_an_item(self) -> None:
        self.assertEqual(mounted_on(self.ITEMS, 2), {3})

    def test_the_ship_is_not_mounted_on_its_item(self) -> None:
        self.assertEqual(mounted_on(self.ITEMS, 4), set())


if __name__ == "__main__":
    unittest.main()
