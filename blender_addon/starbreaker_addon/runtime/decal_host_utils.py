"""Find the host surface under a mesh-decal face (bpy-free).

The engine blends a MeshDecal over the G-buffer of the surface under each of its
pixels (MeshDecalZPassPS -> SetGBufferBlending). A decal face sits a hair above
its host, so the host under it is the host face whose surface is nearest to it.
That is a distance to the face's surface, not to its centre: a large panel's
centre can lie far from a decal on it while a finely cut neighbour's centres lie
close (WOR-1377).

``HostSurfaceIndex`` answers that query with ``mathutils.bvhtree`` inside
Blender and with a plain scan elsewhere (the stubbed test suite).
"""

from __future__ import annotations

from typing import Sequence

Vec3 = tuple[float, float, float]

try:
    from mathutils.bvhtree import BVHTree as _BVHTree
except ImportError:  # pragma: no cover - Blender provides this at runtime.
    _BVHTree = None


def _sub(a: Vec3, b: Vec3) -> Vec3:
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _dot(a: Vec3, b: Vec3) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def _cross(a: Vec3, b: Vec3) -> Vec3:
    return (a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0])


def _triangles(points: Sequence[Vec3]) -> list[tuple[Vec3, Vec3, Vec3]]:
    return [(points[0], points[i], points[i + 1]) for i in range(1, len(points) - 1)]


def closest_point_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3:
    """Closest point to ``p`` on triangle ``abc`` (Ericson, Real-Time Collision Detection 5.1.5)."""

    ab, ac, ap = _sub(b, a), _sub(c, a), _sub(p, a)
    d1, d2 = _dot(ab, ap), _dot(ac, ap)
    if d1 <= 0.0 and d2 <= 0.0:
        return a
    bp = _sub(p, b)
    d3, d4 = _dot(ab, bp), _dot(ac, bp)
    if d3 >= 0.0 and d4 <= d3:
        return b
    vc = d1 * d4 - d3 * d2
    if vc <= 0.0 and d1 >= 0.0 and d3 <= 0.0:
        v = d1 / (d1 - d3)
        return (a[0] + v * ab[0], a[1] + v * ab[1], a[2] + v * ab[2])
    cp = _sub(p, c)
    d5, d6 = _dot(ab, cp), _dot(ac, cp)
    if d6 >= 0.0 and d5 <= d6:
        return c
    vb = d5 * d2 - d1 * d6
    if vb <= 0.0 and d2 >= 0.0 and d6 <= 0.0:
        w = d2 / (d2 - d6)
        return (a[0] + w * ac[0], a[1] + w * ac[1], a[2] + w * ac[2])
    va = d3 * d6 - d5 * d4
    if va <= 0.0 and (d4 - d3) >= 0.0 and (d5 - d6) >= 0.0:
        w = (d4 - d3) / ((d4 - d3) + (d5 - d6))
        return (b[0] + w * (c[0] - b[0]), b[1] + w * (c[1] - b[1]), b[2] + w * (c[2] - b[2]))
    denom = va + vb + vc
    if denom == 0.0:  # degenerate triangle: every vertex test above failed only by rounding
        return a
    v, w = vb / denom, vc / denom
    return (a[0] + ab[0] * v + ac[0] * w, a[1] + ab[1] * v + ac[1] * w, a[2] + ab[2] * v + ac[2] * w)


class HostSurfaceIndex:
    """Nearest host face to a point, by distance to the face's surface."""

    def __init__(self, vertices: Sequence[Vec3], faces: Sequence[Sequence[int]]):
        self._vertices = list(vertices)
        self._faces = [list(face) for face in faces]
        self._tree = _BVHTree.FromPolygons(self._vertices, self._faces) if _BVHTree is not None else None

    def nearest_face(self, point: Vec3) -> int | None:
        """Index (into ``faces``) of the face whose surface is nearest ``point``."""

        if self._tree is not None:
            _location, _normal, index, _distance = self._tree.find_nearest(point)
            return None if index is None else int(index)
        best: tuple[float, int] | None = None
        for index, face in enumerate(self._faces):
            points = [self._vertices[v] for v in face]
            candidates = _triangles(points) or [(points[0], points[0], points[0])]
            for a, b, c in candidates:
                d = _sub(point, closest_point_on_triangle(point, a, b, c))
                distance = _dot(d, d)
                if best is None or distance < best[0]:
                    best = (distance, index)
        return None if best is None else best[1]
