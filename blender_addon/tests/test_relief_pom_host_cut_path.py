"""A host border chain cuts a decal face once, along the chain (WOR-2488, WOR-2594). bpy-free."""

from __future__ import annotations

import unittest

import test_decal_offset  # noqa: F401  (sets up the stub modules)
from starbreaker_addon.runtime.relief_pom_host_cut_path import (
    border_chains,
    cut_runs,
    fold_back_tracks,
)

SQUARE = [(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (0.0, 2.0)]
EPS = 1e-6


class BorderChainTests(unittest.TestCase):
    def test_edges_join_into_one_chain(self) -> None:
        self.assertEqual(sorted(map(len, border_chains([(1, 2), (0, 1), (2, 3)]))), [4])

    def test_a_junction_ends_the_chains(self) -> None:
        chains = border_chains([(0, 1), (1, 2), (1, 3)])
        self.assertEqual(sorted(map(len, chains)), [2, 2, 2])

    def test_a_closed_loop_is_one_chain(self) -> None:
        chains = border_chains([(0, 1), (1, 2), (2, 0)])
        self.assertEqual(len(chains), 1)
        self.assertEqual(chains[0][0], chains[0][-1])


class FoldBackTrackTests(unittest.TestCase):
    """A chain through duplicate vertices can go out to a point and back the same way
    (WOR-2522): that part of the path encloses nothing and is no cut."""

    def test_a_spike_folds_away(self) -> None:
        a, b, c, d = (0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 1.0, 0.0), (2.0, 0.0, 0.0)
        self.assertEqual(fold_back_tracks([a, b, c, b, d]), [a, b, d])

    def test_a_long_spike_folds_away(self) -> None:
        a, b, c, d, e = (0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 1.0, 0.0), (1.0, 2.0, 0.0), (2.0, 0.0, 0.0)
        self.assertEqual(fold_back_tracks([a, b, c, d, c, b, e]), [a, b, e])

    def test_a_repeated_point_is_one_point(self) -> None:
        a, b = (0.0, 0.0, 0.0), (1.0, 0.0, 0.0)
        self.assertEqual(fold_back_tracks([a, a, b, b]), [a, b])

    def test_a_closed_loop_stays(self) -> None:
        a, b, c = (0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (1.0, 1.0, 0.0)
        self.assertEqual(fold_back_tracks([a, b, c, a]), [a, b, c, a])

    def test_a_chain_that_only_goes_out_and_back_is_one_point(self) -> None:
        a, b = (0.0, 0.0, 0.0), (1.0, 0.0, 0.0)
        self.assertEqual(fold_back_tracks([a, b, a]), [a])


class CutRunTests(unittest.TestCase):
    def test_a_bent_chain_is_one_run_through_its_bend(self) -> None:
        runs = list(cut_runs(SQUARE, [(2.0, -1.0), (2.0, 1.0), (2.1, 3.0)], EPS))
        self.assertEqual(len(runs), 1)
        self.assertEqual(runs[0].inner, (1,))
        self.assertEqual((runs[0].start.edge, runs[0].end.edge), (0, 2))

    def test_a_chain_along_the_boundary_is_no_cut(self) -> None:
        self.assertEqual(list(cut_runs(SQUARE, [(-1.0, 0.0), (5.0, 0.0)], EPS)), [])

    def test_a_chain_beside_the_face_is_no_cut(self) -> None:
        self.assertEqual(list(cut_runs(SQUARE, [(5.0, -1.0), (5.0, 3.0)], EPS)), [])

    def test_a_far_point_breaks_the_chain(self) -> None:
        self.assertEqual(list(cut_runs(SQUARE, [(2.0, -1.0), None, (2.0, 3.0)], EPS)), [])

    def test_a_chain_ending_inside_the_face_is_no_cut(self) -> None:
        self.assertEqual(list(cut_runs(SQUARE, [(2.0, -1.0), (2.0, 1.0)], EPS)), [])

    def test_a_chain_through_a_corner_starts_at_the_corner(self) -> None:
        runs = list(cut_runs(SQUARE, [(-1.0, -1.0), (5.0, 5.0)], EPS))
        self.assertEqual(len(runs), 1)
        self.assertAlmostEqual(runs[0].start.point[0], 0.0)
        self.assertAlmostEqual(runs[0].end.point[0], 2.0)


if __name__ == "__main__":
    unittest.main()
