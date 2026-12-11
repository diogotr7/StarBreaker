"""Decal geometry of a projector, bpy-free (WOR-1630).

A projected decal is drawn on its own mesh, not chained into the shared receiver
material (a long chain overflows the Cycles shader stack, WOR-1623). For each
receiver, the importer (``importer/projected_decal_meshes.py``) copies the faces
inside the projector box into a decal mesh:

* ``outside_box`` / ``clip_to_box``: a receiver face in the projector's local frame
  (the box is the cube ``[-1, 1]^3``) cut to the box. Each corner of the cut is a
  weighted sum of the source corners (``{source corner: weight}``), so every corner
  value (position, UV, colour, normal) follows by the same weights. The cut
  (Sutherland-Hodgman) is exact on a convex face; on a concave ngon it can add
  zero-area bridge edges (nothing visible; exported meshes are triangles).
* ``decal_layers``: the draw layer of each projector. Overlapping decals blend in
  scene.json order (the compatibility rule's draw order, WOR-1078). The mesh of a
  projector draws above the meshes of the earlier projectors whose box overlaps its
  own (``depth``), and its material composes them under it (``chain``), so it shows
  what the game's G-buffer holds there. ``limit`` caps a chain (Cycles shader stack);
  the earliest overlapping projectors go first (``dropped``).
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Sequence

from .projected_decal_utils import lower_overlaps

Vec3 = tuple[float, float, float]
Weights = dict[int, float]


def outcode(point: Sequence[float]) -> int:
    """One bit for each face plane of the box the point lies beyond."""
    code = 0
    for axis in range(3):
        if point[axis] > 1.0:
            code |= 1 << (2 * axis)
        elif point[axis] < -1.0:
            code |= 2 << (2 * axis)
    return code


def outside_box(points: Sequence[Sequence[float]]) -> bool:
    """All corners beyond one face plane: the face cannot reach the box (cheap, not exact)."""
    code = -1
    for point in points:
        code &= outcode(point)
    return code != 0


def clip_to_box(points: Sequence[Sequence[float]]) -> list[Weights]:
    """The part of a convex face inside the box, as weights of its corners (empty: none)."""
    polygon: list[tuple[Vec3, Weights]] = [(tuple(p), {i: 1.0}) for i, p in enumerate(points)]  # type: ignore[misc]
    for axis in range(3):
        for sign in (1.0, -1.0):
            if not polygon:
                return []
            clipped: list[tuple[Vec3, Weights]] = []
            for index, (current, weights) in enumerate(polygon):
                previous, previous_weights = polygon[index - 1]
                d_current, d_previous = 1.0 - sign * current[axis], 1.0 - sign * previous[axis]
                # A corner on the plane counts as inside: no cut there, so no repeated corner.
                if (d_current > 0.0 and d_previous < 0.0) or (d_current < 0.0 and d_previous > 0.0):
                    t = d_previous / (d_previous - d_current)
                    cut = tuple(a + t * (b - a) for a, b in zip(previous, current))
                    mixed = {k: w * (1.0 - t) for k, w in previous_weights.items()}
                    for k, w in weights.items():
                        mixed[k] = mixed.get(k, 0.0) + w * t
                    clipped.append((cut, {k: w for k, w in mixed.items() if w != 0.0}))  # type: ignore[arg-type]
                if d_current >= 0.0:
                    clipped.append((current, weights))
            polygon = clipped
    return [weights for _, weights in polygon] if len(polygon) >= 3 else []


@dataclass(frozen=True)
class DecalLayer:
    """Where one projector's decal mesh draws and what its material composes."""

    chain: tuple[int, ...]  # projector indices, scene.json order, ending with this projector
    depth: int  # 1 = directly on the receiver; above every earlier overlapping layer
    dropped: int  # earlier overlapping projectors left out of ``chain`` by the limit


def decal_layers(frames: Sequence[object | None], limit: int) -> list[DecalLayer | None]:
    """The layer of each projector (``None`` for one that is not composed: no frame)."""
    lower = lower_overlaps(frames)  # type: ignore[arg-type]
    layers: list[DecalLayer | None] = []
    for index, frame in enumerate(frames):
        if frame is None:
            layers.append(None)
            continue
        below = lower[index]
        depth = 1 + max((layers[j].depth for j in below), default=0)  # type: ignore[union-attr]
        kept = below[max(0, len(below) - (limit - 1)):]
        layers.append(DecalLayer(chain=(*kept, index), depth=depth, dropped=len(below) - len(kept)))
    return layers
