"""Camera solve core on a synthetic ship: boxes drawn as edge pixels.

Each test draws the boxes from a known camera (the 'screenshot'), starts the
solve from a moved camera with another FOV, and checks the known camera comes
back. No Blender: the boxes' edges are both the image and the model points.
"""
import math
import unittest

import numpy as np

from scripts.shader_compare.camera import Camera, euler_to_matrix, look_at, matrix_to_euler, perturbed
from scripts.shader_compare.edges import distance_transform, edge_mask, sample
from scripts.shader_compare.solve import (_camera, _dolly, _params, camera_error, edge_points_from_passes,
                                          edges_near_ship, fit_camera, search_camera)

W, H = 640, 360


def box_edges(centre, size, step=0.05):
    c, s = np.asarray(centre, float), np.asarray(size, float) / 2
    corners = np.array([[x, y, z] for x in (-1, 1) for y in (-1, 1) for z in (-1, 1)]) * s + c
    pts = []
    for i in range(8):
        for j in range(i + 1, 8):
            if np.sum(corners[i] != corners[j]) == 1:
                n = max(2, int(np.linalg.norm(corners[j] - corners[i]) / step))
                t = np.linspace(0, 1, n)[:, None]
                pts.append(corners[i] * (1 - t) + corners[j] * t)
    return np.concatenate(pts)


# A synthetic 'ship': a long hull, a wing, a fin (arbitrary sizes, metres).
SHIP = np.concatenate([
    box_edges((0, 0, 0), (20, 6, 4)),
    box_edges((-2, 0, -1), (6, 22, 0.6)),
    box_edges((-8, 0, 3), (3, 0.5, 4)),
])


def ship_surface(n, seed):
    """Random points on the faces of the ship's boxes (paint or greebles)."""
    rng = np.random.default_rng(seed)
    out = []
    for centre, size, count in (((0, 0, 0), (20, 6, 4), n), ((-2, 0, -1), (6, 22, 0.6), n),
                                ((-8, 0, 3), (3, 0.5, 4), n // 4)):
        p = rng.uniform(-1, 1, (count, 3))
        axis = rng.integers(0, 3, count)
        p[np.arange(count), axis] = np.sign(p[np.arange(count), axis])
        out.append(p * np.asarray(size, float) / 2 + np.asarray(centre, float))
    return np.concatenate(out)


def draw(cam, points):
    xy, depth = cam.project(points)
    ok = (depth > 0) & (xy[:, 0] >= 0) & (xy[:, 1] >= 0) & (xy[:, 0] < W) & (xy[:, 1] < H)
    mask = np.zeros((H, W), bool)
    mask[xy[ok, 1].astype(int), xy[ok, 0].astype(int)] = True
    return mask


def true_camera(fov, direction):
    # Distance chosen so the ship (about 22 m across) fills most of the frame.
    dist = 16.0 / math.tan(math.radians(fov) / 2)
    loc = np.asarray(direction, float) / np.linalg.norm(direction) * dist
    return Camera(list(loc), look_at(loc, (0, 0, 0)), fov, W, H)


def moved(cam, fov, seed):
    return perturbed(cam, fov, move_frac=0.03, rot_deg=2.0, seed=seed)


class CameraTests(unittest.TestCase):
    def test_euler_round_trip(self):
        e = [0.3, -0.4, 1.2]
        np.testing.assert_allclose(matrix_to_euler(euler_to_matrix(e)), e, atol=1e-12)

    def test_look_at_centres_target(self):
        cam = Camera([30, -20, 8], look_at([30, -20, 8], [1, 2, 3]), 70, W, H)
        xy, depth = cam.project(np.array([[1.0, 2.0, 3.0]]))
        np.testing.assert_allclose(xy[0], [W / 2, H / 2], atol=1e-9)
        self.assertGreater(depth[0], 0)

    def test_focal_from_horizontal_fov(self):
        cam = Camera([0, 0, 0], [0, 0, 0], 90.0, 200, 100)
        self.assertAlmostEqual(cam.focal_px, 100.0)
        # Camera at the origin looks down -Z: a point at 45 degrees right lands on the right border.
        xy, _ = cam.project(np.array([[1.0, 0.0, -1.0]]))
        np.testing.assert_allclose(xy[0], [200, 50], atol=1e-9)

    def test_json_round_trip(self):
        cam = Camera([1, 2, 3], [0.1, 0.2, 0.3], 65.0, W, H)
        self.assertEqual(Camera.from_json(cam.to_json()), cam)


class EdgeTests(unittest.TestCase):
    def test_distance_transform_exact_within_cap(self):
        mask = np.zeros((40, 50), bool)
        mask[10, 20] = True
        d = distance_transform(mask, 15)
        self.assertEqual(d[10, 20], 0)
        self.assertAlmostEqual(d[13, 24], 5.0)
        self.assertEqual(d[39, 49], 15.0)

    def test_sample_uses_pixel_centres(self):
        grid = np.arange(12, dtype=float).reshape(3, 4)
        self.assertAlmostEqual(sample(grid, np.array([[1.5, 1.5]]))[0], grid[1, 1])
        self.assertAlmostEqual(sample(grid, np.array([[2.0, 1.5]]))[0], (grid[1, 1] + grid[1, 2]) / 2)

    def test_edge_mask_thins_a_diagonal_step(self):
        # A down-right diagonal step: one thin line, not a two-pixel band.
        yy, xx = np.mgrid[0:40, 0:40]
        img = (xx - yy > 0).astype(float)
        m = edge_mask(img)
        self.assertGreater(m.sum(), 30)
        self.assertLessEqual(m.sum(axis=1)[5:35].max(), 2)

    def test_edge_mask_ignores_noise_on_flat_areas(self):
        rng = np.random.default_rng(0)
        img = rng.normal(0.5, 0.01, (60, 80))
        img[:, 40:] += 0.4
        cols = np.nonzero(edge_mask(img).any(axis=0))[0]
        self.assertTrue(set(cols) <= {39, 40}, cols)

    def test_edge_mask_finds_a_step(self):
        img = np.zeros((20, 30))
        img[:, 15:] = 1.0
        cols = np.nonzero(edge_mask(img).any(axis=0))[0]
        self.assertTrue(set(cols) <= {14, 15}, cols)


class PassPointTests(unittest.TestCase):
    def test_outline_and_crease_from_passes(self):
        # A camera at the origin looking down -Z at a wall at z=-10 with a
        # nearer square (z=-5) in front: the square's border is an outline,
        # a fold in the wall is a crease, the flat wall gives nothing.
        h, w = 40, 60
        cam = Camera([0, 0, 0], [0, 0, 0], 60.0, w, h)
        pos = np.zeros((h, w, 3))
        pos[..., 2] = -10.0
        nrm = np.zeros((h, w, 3))
        nrm[..., 2] = 1.0
        nrm[:, 45:] = [0.7071, 0, 0.7071]  # fold at column 45
        pos[10:20, 10:20, 2] = -5.0
        alpha = np.ones((h, w))
        pts = edge_points_from_passes(cam, pos, nrm, alpha)
        near = pts[pts[:, 2] == -5.0]
        self.assertEqual(len(near), 36)  # the square's border ring, 10x10 minus 8x8
        far = pts[pts[:, 2] == -10.0]
        self.assertGreater(len(far), 0)
        self.assertLess(len(far), 2 * h + 1)


class SolveTests(unittest.TestCase):
    def check(self, true_fov, init_fov, direction, seed):
        truth = true_camera(true_fov, direction)
        target = draw(truth, SHIP)
        maps = [(distance_transform(target, cap), cap) for cap in (12, 4)]
        init = moved(truth, init_fov, seed=seed)
        before = camera_error(init, truth, SHIP)
        self.assertGreater(before["reprojection_mean_px"], 10)  # the start is really off
        start = search_camera(SHIP, distance_transform(target, 40), 40, init)
        res = fit_camera(SHIP, maps, start)
        err = camera_error(res.camera, truth, SHIP)
        self.assertLess(err["reprojection_mean_px"], 0.5, err)
        self.assertLess(abs(err["fov_error_deg"]), 0.5, err)
        self.assertLess(err["rotation_error_deg"], 0.2, err)

    def test_recovers_camera_at_60_70_80_from_a_70_degree_start(self):
        for i, (fov, direction) in enumerate([(60, (1, -1, 0.4)), (70, (-1, -1, 0.3)), (80, (0, -1, 0.15))]):
            with self.subTest(fov=fov):
                self.check(fov, 70.0, direction, seed=i)

    def test_busy_inside_does_not_shrink_the_ship(self):
        # A real screenshot: the ship's inside is full of edges the model does
        # not have (paint), and the model has edges the image does not resolve
        # (greebles). One-way, shrinking the ship onto its busy inside scored
        # better than the true camera (WOR-1328).
        for i, (fov, direction) in enumerate([(60, (1, -1, 0.4)), (70, (-1, -1, 0.3))]):
            with self.subTest(fov=fov):
                truth = true_camera(fov, direction)
                target = draw(truth, SHIP) | draw(truth, ship_surface(3000, seed=100 + i))
                model = np.concatenate([SHIP, ship_surface(3000, seed=200 + i)])
                init = moved(truth, 70.0, seed=i)
                cover = draw(init, ship_surface(20000, seed=300 + i))
                start = search_camera(model, distance_transform(target, 40), 40, init,
                                      ship_edges=edges_near_ship(target, cover, 40))
                res = fit_camera(model, [(distance_transform(target, cap), cap) for cap in (12, 4)], start)
                err = camera_error(res.camera, truth, SHIP)
                self.assertLess(err["reprojection_mean_px"], 1.0, err)

    def test_fov_parameter_is_a_dolly_zoom(self):
        # Changing only the FOV parameter keeps the image of points at the
        # reference depth in place: FOV and distance are separate search
        # directions, not one shallow coupled valley (WOR-1328, side view).
        cam = true_camera(60, (1, 0, 0.12))
        dolly = _dolly(cam, SHIP)
        p = _params(cam)
        q = p.copy()
        q[6] = 50.0
        a, b = _camera(p, cam, dolly), _camera(q, cam, dolly)
        np.testing.assert_allclose(a.location, cam.location)
        forward = -euler_to_matrix(cam.rotation_euler)[:, 2]
        right = euler_to_matrix(cam.rotation_euler)[:, 0]
        at_ref = np.asarray(cam.location) + forward * dolly[0] + right * np.array([[-5.0], [0.0], [7.0]])
        np.testing.assert_allclose(b.project(at_ref)[0], a.project(at_ref)[0], atol=1e-6)
        self.assertGreater(np.linalg.norm(np.asarray(b.location) - cam.location), 1.0)

    def test_two_identical_images_give_zero_distance(self):
        truth = true_camera(70, (1, -1, 0.4))
        target = draw(truth, SHIP)
        res = fit_camera(SHIP, [(distance_transform(target, 4), 4)], truth)
        self.assertLess(camera_error(res.camera, truth, SHIP)["reprojection_mean_px"], 0.3)


if __name__ == "__main__":
    unittest.main()
