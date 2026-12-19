"""Point containment for ``interiors[].room_volumes[]`` segments (bpy-free, numpy).

The add-on side of ``RoomVolume::contains`` (``crates/starbreaker-3d/src/socpak/room_containment.rs``),
vectorised over points: box (inclusive), prism (``points`` in the segment XY plane, extruded
along +Z by ``height`` from the lowest point, even-odd rule) and closed triangle soup (parity
of the triangles a +Z ray crosses, with edges and vertices owned by exactly one side, so a
point on a shared edge is counted once). Both sides must agree on every case (contract:
"Room volumes").

``room_index_of_points`` answers which room each point sits in: the first segment, in record
order, that contains it. Points are container-local, the frame of ``lights[]``.
"""

from __future__ import annotations

from typing import Any, Sequence

import numpy as np


def segment_to_container(segment: dict[str, Any]) -> np.ndarray:
    """The segment's ``transform`` (4x4 column-major) as a row-major matrix."""
    return np.asarray(segment["transform"], dtype=np.float64).reshape(4, 4).T


def segment_contains(segment: dict[str, Any], points: np.ndarray) -> np.ndarray:
    """Whether each container-local point ``(N, 3)`` lies inside this segment."""
    points = np.asarray(points, dtype=np.float64).reshape(-1, 3)
    to_segment = np.linalg.inv(segment_to_container(segment))
    local = points @ to_segment[:3, :3].T + to_segment[:3, 3]
    finite = np.isfinite(local).all(axis=1)
    kind = segment.get("kind")
    if kind == "box":
        low, high = np.asarray(segment["box_min"], np.float64), np.asarray(segment["box_max"], np.float64)
        inside = ((low <= local) & (local <= high)).all(axis=1)
    elif kind == "prism":
        inside = _prism_contains(np.asarray(segment["points"], np.float64), float(segment["height"]), local)
    elif kind == "trimesh":
        inside = _trimesh_contains(np.asarray(segment["vertices"], np.float64).reshape(-1, 3, 3), local)
    else:
        inside = np.zeros(len(local), dtype=bool)
    return inside & finite


def room_index_of_points(segments: Sequence[dict[str, Any]], points: np.ndarray) -> np.ndarray:
    """For each point, the index into ``segments`` of the first segment containing it, or -1."""
    points = np.asarray(points, dtype=np.float64).reshape(-1, 3)
    result = np.full(len(points), -1, dtype=np.int64)
    for index, segment in enumerate(segments):
        open_ = result < 0
        if not open_.any():
            break
        hit = np.zeros(len(points), dtype=bool)
        hit[open_] = segment_contains(segment, points[open_])
        result[hit] = index
    return result


def _prism_contains(polygon: np.ndarray, height: float, local: np.ndarray) -> np.ndarray:
    if len(polygon) == 0:
        return np.zeros(len(local), dtype=bool)
    base = polygon[:, 2].min()
    x, y, z = local[:, 0], local[:, 1], local[:, 2]
    inside = np.zeros(len(local), dtype=bool)
    for index in range(len(polygon)):
        a, b = polygon[index], polygon[(index + 1) % len(polygon)]
        straddles = (a[1] > y) != (b[1] > y)
        with np.errstate(divide="ignore", invalid="ignore"):
            cross_x = (b[0] - a[0]) * (y - a[1]) / (b[1] - a[1]) + a[0]
        inside ^= straddles & (x < cross_x)
    return inside & (z >= base) & (z <= base + height)


def _trimesh_contains(triangles: np.ndarray, local: np.ndarray) -> np.ndarray:
    crossings = np.zeros(len(local), dtype=np.int64)
    for triangle in triangles:
        a, b, c = (triangle[k] - local for k in range(3))
        crossings += _upward_ray_crosses(a, b, c)
    return crossings % 2 == 1


def _upward_ray_crosses(a: np.ndarray, b: np.ndarray, c: np.ndarray) -> np.ndarray:
    """Whether the +Z ray from the origin crosses each triangle ``abc`` (corners relative to the point)."""
    ab, ab_left, ab_ok = _edge_side(a, b)
    bc, bc_left, bc_ok = _edge_side(b, c)
    ca, ca_left, ca_ok = _edge_side(c, a)
    area = ab + bc + ca
    with np.errstate(divide="ignore", invalid="ignore"):
        ahead = (bc * a[:, 2] + ca * b[:, 2] + ab * c[:, 2]) / area > 0.0
    return ab_ok & bc_ok & ca_ok & (ab_left == bc_left) & (bc_left == ca_left) & (area != 0.0) & ahead


def _edge_side(a: np.ndarray, b: np.ndarray) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Signed area of the directed edge ``a -> b`` about the origin, whether the origin is to its
    left, and whether the edge has extent. A point on the edge's line is placed as if it sat an
    infinitesimal (e, e^2) further along +X, +Y; the area is evaluated in one vertex order
    whichever way the edge runs, so two triangles sharing an edge get opposite sides."""
    ax, ay, bx, by = a[:, 0], a[:, 1], b[:, 0], b[:, 1]
    reversed_ = (bx < ax) | ((bx == ax) & (by < ay))
    fx, fy = np.where(reversed_, bx, ax), np.where(reversed_, by, ay)
    sx, sy = np.where(reversed_, ax, bx), np.where(reversed_, ay, by)
    forward = fx * sy - fy * sx
    area = np.where(reversed_, -forward, forward)
    left = np.where(area != 0.0, area > 0.0, np.where(ay != by, ay > by, bx > ax))
    ok = (area != 0.0) | (ay != by) | (ax != bx)
    return np.where(area != 0.0, area, 0.0), left, ok
