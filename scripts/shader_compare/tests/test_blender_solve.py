"""The solve loop's stop rule (``blender_solve.solve``), without Blender.

``bpy`` and the Blender passes are stubbed: each outer step "moves" the camera
by a scripted number of pixels, so the test checks what the loop records when
it stops early and when it runs out of steps (WOR-1426: a camera that still
moved 2.3 px in its last step was written as solved, from a start too far off).
"""
import sys
import types
import unittest
from pathlib import Path

import numpy as np

sys.modules.setdefault("bpy", types.ModuleType("bpy"))

from scripts.shader_compare import blender_solve  # noqa: E402
from scripts.shader_compare.camera import Camera  # noqa: E402
from scripts.shader_compare.solve import FitResult  # noqa: E402


def run(moves, max_outer=3):
    """``solve`` with each step moving the camera ``moves[i]`` px; returns (camera, log lines)."""
    queue = list(moves)
    stubs = {
        "edge_mask": lambda rgb: np.ones(rgb.shape[:2], bool),
        "distance_transform": lambda edges, cap: np.zeros(edges.shape),
        "render_passes": lambda cam, scratch, hidden: (None, None, np.ones((4, 4))),
        "edge_points_from_passes": lambda cam, *a: np.zeros((100, 3)),
        "edges_near_ship": lambda *a: np.zeros((10, 2)),
        "search_camera": lambda points, dist, cap, cam, **kw: cam,
        "fit_camera": lambda points, levels, start, fix_fov=False: FitResult(start, 1.0, 1),
        "camera_error": lambda a, b, points: {"reprojection_mean_px": queue.pop(0)},
    }
    saved = {k: getattr(blender_solve, k) for k in stubs}
    lines = []
    try:
        for k, v in stubs.items():
            setattr(blender_solve, k, v)
        init = Camera([0.0, -10.0, 0.0], [1.5, 0.0, 0.0], 86.0, 4, 4)
        cam, _ = blender_solve.solve(np.zeros((4, 4, 3)), init, Path("."), max_outer=max_outer, log=lines.append)
    finally:
        for k, v in saved.items():
            setattr(blender_solve, k, v)
    return cam, lines


class StopRule(unittest.TestCase):
    def test_converged_when_last_step_is_below_stop(self):
        cam, lines = run([30.0, 0.4])
        self.assertTrue(cam.extra["solve"]["converged"])
        self.assertEqual(len(cam.extra["solve"]["steps"]), 2)
        self.assertFalse(any("WARNING" in s for s in lines))

    def test_not_converged_when_steps_run_out(self):
        cam, lines = run([36.3, 6.3, 2.3])
        self.assertFalse(cam.extra["solve"]["converged"])
        self.assertTrue(any("not converged" in s for s in lines))

    def test_more_steps_reach_the_stop(self):
        cam, _ = run([36.3, 6.3, 2.3, 0.5], max_outer=5)
        self.assertTrue(cam.extra["solve"]["converged"])
        self.assertEqual(len(cam.extra["solve"]["steps"]), 4)


if __name__ == "__main__":
    unittest.main()
