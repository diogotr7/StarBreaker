"""Camera solve core: fit a camera so ship edge points land on image edges.

Pure numpy (no bpy), so the unit tests run it on synthetic data and
``blender_solve.py`` runs the same code inside Blender.

How a solve works (``blender_solve.py`` drives the outer loop):
1. Blender renders the ship's world position and face normal for every pixel
   from the current camera. ``edge_points_from_passes`` keeps the visible
   outline (alpha or depth jumps) and creases (face normal turns by more than
   ``crease_deg``) as world-space points. Hidden geometry never becomes a
   point, because the render did the visibility.
2. The score of a camera (location, XYZ Euler, horizontal FOV) is the mean
   capped distance from each projected point to the nearest screenshot edge.
   First step only: ``search_camera`` samples cameras around the rough start
   (cross-entropy method) with a wide cap. A ship has many edges, so from a
   start 30+ px off, plain descent stops in a local minimum; sampling does not.
   The search score is two-way: it adds the mean distance from the screenshot
   edges near the ship (``edges_near_ship``) to the projected points. On a
   real screenshot the one-way score preferred a camera that shrank the ship
   onto its own busy inside (paint and panel edges): about 110 px short at a
   wing tip, with a better score than the true camera (WOR-1328).
   Search and fit move the FOV as a dolly zoom (``_camera``): the camera
   backs off as the FOV narrows, so the ship's size on screen stays. A side
   view barely tells FOV from distance; as separate parameters, the search
   stopped in that shallow valley 6 degrees short (WOR-1328).
3. ``fit_camera``: Levenberg-Marquardt on the per-point distances, smaller
   caps (precision; clutter such as the hangar stops pulling).
4. Render again from the new camera and repeat until the camera stops moving
   (silhouette points slide over curved hulls as the view changes).

Matching only the outline points was tried and is degenerate: a camera
20 px off scored better than the true one, as the outline lands on inner
edges and shadows.

``camera_error`` measures a solved camera against a known one (proof runs);
``dolly_zoom`` gives the pixel cost of an FOV error alone.
"""
from __future__ import annotations

import math
from dataclasses import dataclass

import numpy as np

from .camera import Camera, euler_to_matrix
from .edges import distance_transform, sample


def _view_depth(cam: Camera, points: np.ndarray) -> np.ndarray:
    q = (points - np.asarray(cam.location)) @ cam.matrix
    return -q[..., 2]


def edge_points_from_passes(cam: Camera, position: np.ndarray, normal: np.ndarray, alpha: np.ndarray,
                            crease_deg: float = 30.0, depth_jump: float = 0.03,
                            max_points: int = 20000, seed: int = 0) -> np.ndarray:
    """World points on the visible outline and creases of a rendered object.

    ``position``/``normal``: (H,W,3) world position and face normal per pixel;
    ``alpha``: (H,W), > 0.5 where the object covers the pixel.
    A depth jump counts as an outline when the far pixel is more than
    ``depth_jump`` (relative) further away; the near pixel is kept.
    """
    cover = alpha > 0.5
    depth = np.where(cover, _view_depth(cam, position.reshape(-1, 3)).reshape(cover.shape), np.inf)
    n = normal / np.maximum(np.linalg.norm(normal, axis=-1, keepdims=True), 1e-12)
    cos_crease = math.cos(math.radians(crease_deg))
    outline = np.zeros_like(cover)
    crease = np.zeros_like(cover)
    for dy, dx in ((0, 1), (1, 0), (0, -1), (-1, 0)):
        nb_depth = np.roll(depth, (-dy, -dx), axis=(0, 1))
        nb_n = np.roll(n, (-dy, -dx), axis=(0, 1))
        # np.roll wraps; the wrapped border row/column is not a neighbour.
        valid = np.ones_like(cover)
        if dy == 1:
            valid[-1, :] = False
        if dy == -1:
            valid[0, :] = False
        if dx == 1:
            valid[:, -1] = False
        if dx == -1:
            valid[:, 0] = False
        far = nb_depth > depth * (1.0 + depth_jump)
        outline |= cover & valid & far
        near_same = cover & valid & ~far & (nb_depth < depth * (1.0 + depth_jump)) & \
            (depth < nb_depth * (1.0 + depth_jump))
        crease |= near_same & (np.sum(n * nb_n, axis=-1) < cos_crease)
    pts = position[outline | crease]
    if len(pts) > max_points:
        pts = pts[np.random.default_rng(seed).choice(len(pts), max_points, replace=False)]
    return pts


def _params(cam: Camera) -> np.ndarray:
    return np.array([*cam.location, *cam.rotation_euler, cam.fov_deg], float)


def _dolly(cam: Camera, points: np.ndarray) -> tuple[float, float]:
    """Reference of the dolly-zoom FOV parameter: median view depth and FOV of ``cam``."""
    return float(np.median(_view_depth(cam, points))), cam.fov_deg


def _camera(p: np.ndarray, like: Camera, dolly: tuple[float, float]) -> Camera:
    """Camera of parameters ``p``; the FOV parameter is a dolly zoom.

    Changing ``p[6]`` alone also moves the camera along its view axis so that
    the image scale at the reference depth stays the same (``_dolly``). FOV
    and distance trade off along that valley (a side view barely tells them
    apart); one parameter per direction lets the diagonal search spread and
    the Levenberg-Marquardt scaling walk it (WOR-1328).
    """
    depth, fov0 = dolly
    k = math.tan(math.radians(fov0) / 2) / math.tan(math.radians(p[6]) / 2)
    forward = -euler_to_matrix(p[3:6])[:, 2]
    loc = p[:3] - forward * depth * (k - 1.0)
    return Camera(list(loc), list(p[3:6]), float(p[6]), like.width, like.height, dict(like.extra))


def dolly_zoom(cam: Camera, fov_deg: float, points: np.ndarray) -> Camera:
    """``cam`` zoomed to ``fov_deg``, moved along its view axis so the image
    scale at the median depth of ``points`` stays the same."""
    p = _params(cam)
    p[6] = fov_deg
    return _camera(p, cam, _dolly(cam, points))


def _residuals(p: np.ndarray, like: Camera, dolly, points: np.ndarray, dist: np.ndarray,
               limit: float) -> np.ndarray:
    cam = _camera(p, like, dolly)
    xy, depth = cam.project(points)
    r = sample(dist, xy)
    off = (depth <= 0) | (xy[:, 0] < 0) | (xy[:, 1] < 0) | (xy[:, 0] > cam.width) | (xy[:, 1] > cam.height)
    return np.where(off, limit, r)


def edges_near_ship(edges: np.ndarray, cover: np.ndarray, margin: int) -> np.ndarray:
    """Pixel centres (N,2) of the image edges within ``margin`` px of ``cover``.

    ``cover``: (H,W) True where the start camera sees the ship. The margin is
    how far the start may be off, so the true outline is inside the region.
    """
    near = distance_transform(cover, margin) < margin
    y, x = np.nonzero(edges & near)
    return np.stack([x, y], axis=1) + 0.5


def _reverse_distances(cam: Camera, points: np.ndarray, image_xy: np.ndarray, cap: float) -> np.ndarray:
    """Capped distance from each image edge pixel to the nearest projected point.

    Computed on a grid ``cell`` px wide (``cap`` / 12 cells), so the distance
    transform stays cheap: one runs for every sampled camera.
    """
    cell = max(1, int(round(cap / 12)))
    gw, gh = -(-cam.width // cell), -(-cam.height // cell)
    xy, depth = cam.project(points)
    ok = (depth > 0) & (xy[:, 0] >= 0) & (xy[:, 1] >= 0) & (xy[:, 0] < cam.width) & (xy[:, 1] < cam.height)
    grid = np.zeros((gh, gw), bool)
    grid[(xy[ok, 1] // cell).astype(int), (xy[ok, 0] // cell).astype(int)] = True
    limit = int(math.ceil(cap / cell))
    d = distance_transform(grid, limit)[(image_xy[:, 1] // cell).astype(int), (image_xy[:, 0] // cell).astype(int)]
    return np.minimum(d * cell, cap)


def search_camera(points: np.ndarray, dist: np.ndarray, cap: float, init: Camera,
                  ship_edges: np.ndarray | None = None,
                  spread_frac: float = 0.05, spread_deg: float = 3.0, spread_fov_deg: float = 10.0,
                  fix_fov: bool = False, rounds: int = 40, population: int = 200,
                  sample_points: int = 4000, seed: int = 0) -> Camera:
    """Cross-entropy search for the best-scoring camera near ``init``.

    Each round samples ``population`` cameras from a normal distribution (sd:
    ``spread_frac`` of the distance to the points, ``spread_deg`` of rotation
    per Euler axis, ``spread_fov_deg``), keeps the best 10 % and refits the
    distribution to them. The spreads are the expected error of the start
    camera, not limits: the distribution follows the best samples.

    The score is two-way when ``ship_edges`` (``edges_near_ship``) is given:
    the mean distance of the model points to image edges, plus the mean
    distance of those image edges to the projected points. One way only, a
    camera that shrinks the ship onto its own busy inside (paint, panel
    lines) scores better than the true one; the second way leaves the true
    outline unexplained for such a camera.
    """
    rng = np.random.default_rng(seed)
    pts = points if len(points) <= sample_points else points[rng.choice(len(points), sample_points, replace=False)]
    mean = _params(init)
    dolly = _dolly(init, pts)
    distance = float(np.median(np.linalg.norm(pts - np.asarray(init.location), axis=1)))
    sd = np.array([spread_frac * distance] * 3 + [math.radians(spread_deg)] * 3 +
                  [0.0 if fix_fov else spread_fov_deg])
    elite = max(2, population // 10)

    def score(p):
        s = float(_residuals(p, init, dolly, pts, dist, cap).mean())
        if ship_edges is not None:
            s += float(_reverse_distances(_camera(p, init, dolly), points, ship_edges, cap).mean())
        return s

    for _ in range(rounds):
        cand = np.vstack([mean, mean + rng.normal(size=(population, 7)) * sd])
        scores = np.array([score(c) for c in cand])
        best = cand[np.argsort(scores)[:elite]]
        mean = best[0] if scores.min() < score(best.mean(0)) else best.mean(0)
        sd = np.maximum(best.std(0), sd * 0.3)
    return _camera(mean, init, dolly)


@dataclass
class FitResult:
    camera: Camera
    mean_distance_px: float
    iterations: int


def fit_camera(points: np.ndarray, levels: list[tuple[np.ndarray, float]], init: Camera,
               fix_fov: bool = False, max_iter: int = 100) -> FitResult:
    """Levenberg-Marquardt fit of ``init`` to the edge distance maps.

    ``levels``: ``[(map, cap), ...]`` from coarse to fine; each map is
    ``edges.distance_transform(edge_mask, cap)`` of the screenshot, at the
    camera's resolution. Needs a start within a few pixels (``search_camera``).
    """
    p = _params(init)
    dolly = _dolly(init, points)
    dist_scale = max(float(np.median(np.linalg.norm(points - np.asarray(init.location), axis=1))), 1e-6)
    # Finite-difference steps that move a point by roughly 0.3 px.
    px = 0.3 / init.focal_px
    steps = np.array([dist_scale * px] * 3 + [px] * 3 + [math.degrees(px) * 2.0])
    active = np.arange(6 if fix_fov else 7)
    total_iter = 0
    pts = points
    for dist, cap in levels:
        lam = 1e-3
        r = _residuals(p, init, dolly, pts, dist, cap)
        cost = float(r @ r)
        for _ in range(max_iter):
            total_iter += 1
            jac = np.empty((len(r), len(active)))
            for j, k in enumerate(active):
                d = np.zeros(7)
                d[k] = steps[k]
                jac[:, j] = (_residuals(p + d, init, dolly, pts, dist, cap) -
                             _residuals(p - d, init, dolly, pts, dist, cap)) / (2 * steps[k])
            jtj = jac.T @ jac
            g = jac.T @ r
            improved = False
            while lam < 1e8:
                a = jtj + lam * np.diag(np.diag(jtj) + 1e-12)
                try:
                    delta = -np.linalg.solve(a, g)
                except np.linalg.LinAlgError:
                    lam *= 10
                    continue
                trial = p.copy()
                trial[active] += delta
                r_new = _residuals(trial, init, dolly, pts, dist, cap)
                c_new = float(r_new @ r_new)
                if c_new < cost:
                    small = np.all(np.abs(delta) < steps[active] * 0.05)
                    p, r, cost, lam = trial, r_new, c_new, max(lam / 3, 1e-7)
                    improved = True
                    break
                lam *= 4
            if not improved or small:
                break
    final_dist, final_cap = levels[-1]
    r = _residuals(p, init, dolly, points, final_dist, final_cap)
    return FitResult(_camera(p, init, dolly), float(np.mean(r)), total_iter)


def camera_error(solved: Camera, truth: Camera, points: np.ndarray) -> dict:
    """How far ``solved`` is from ``truth``: pose, FOV, and pixel shift of ``points``."""
    rel = euler_to_matrix(solved.rotation_euler).T @ euler_to_matrix(truth.rotation_euler)
    angle = math.degrees(math.acos(max(-1.0, min(1.0, (np.trace(rel) - 1) / 2))))
    a, _ = solved.project(points)
    b, _ = truth.project(points)
    shift = np.linalg.norm(a - b, axis=1)
    loc_err = float(np.linalg.norm(np.asarray(solved.location) - np.asarray(truth.location)))
    distance = float(np.median(np.linalg.norm(points - np.asarray(truth.location), axis=1)))
    return {
        "location_error_m": loc_err,
        "location_error_pct_of_distance": 100.0 * loc_err / distance,
        "rotation_error_deg": angle,
        "fov_error_deg": solved.fov_deg - truth.fov_deg,
        "reprojection_mean_px": float(shift.mean()),
        "reprojection_max_px": float(shift.max()),
    }
