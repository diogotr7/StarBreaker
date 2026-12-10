"""Host corner values under a relief-only POM decal face (WOR-1388). bpy-free.

In the game a relief-only POM decal writes its normal and diffuse over the G-buffer of the
host surface below it (``MeshDecalZPassPS`` -> ``SetGBufferBlending``); the host keeps its
own texture, reflectance and gloss. Cycles has no G-buffer, so the decal face shades as the
host material itself, and the host's corner values (UV sets, vertex colour) must exist on
the decal face's corners. The mesh step picks one host triangle per decal face; this module
gives each decal corner the host value at its position.

- ``plane_barycentric``: weights of a point in a triangle's plane. Not clamped: a decal
  face may reach past the one host triangle picked for it, and the host attributes are
  linear across the coplanar host surface, so the weights extrapolate.
- ``host_corner_values``: the host corner values at each decal corner.
"""

from __future__ import annotations

from typing import Sequence

Vec3 = Sequence[float]


def _sub(a: Vec3, b: Vec3) -> tuple[float, float, float]:
    return (a[0] - b[0], a[1] - b[1], a[2] - b[2])


def _dot(a: Vec3, b: Vec3) -> float:
    return a[0] * b[0] + a[1] * b[1] + a[2] * b[2]


def plane_barycentric(point: Vec3, a: Vec3, b: Vec3, c: Vec3) -> tuple[float, float, float]:
    """Barycentric weights of ``point`` projected into the plane of triangle ``a b c``.

    Raises ``ValueError`` for a degenerate (zero-area) triangle."""
    e1, e2, d = _sub(b, a), _sub(c, a), _sub(point, a)
    d11, d12, d22 = _dot(e1, e1), _dot(e1, e2), _dot(e2, e2)
    det = d11 * d22 - d12 * d12
    if det <= 1e-12 * d11 * d22 or det == 0.0:
        raise ValueError("degenerate host triangle")
    d1, d2 = _dot(d, e1), _dot(d, e2)
    v = (d22 * d1 - d12 * d2) / det
    w = (d11 * d2 - d12 * d1) / det
    return (1.0 - v - w, v, w)


def host_corner_values(
    corners: Sequence[Vec3],
    triangle: Sequence[Vec3],
    triangle_values: Sequence[Sequence[float]],
) -> list[tuple[float, ...]]:
    """The host value at each decal corner, interpolated from the host triangle's corners."""
    a, b, c = triangle
    va, vb, vc = triangle_values
    out = []
    for corner in corners:
        wa, wb, wc = plane_barycentric(corner, a, b, c)
        out.append(tuple(wa * x + wb * y + wc * z for x, y, z in zip(va, vb, vc)))
    return out
