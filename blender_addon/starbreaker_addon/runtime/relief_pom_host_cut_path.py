"""Where a host border runs across a decal face, in the face's own plane (WOR-2488). bpy-free.

Used by ``importer/relief_pom_host_foreign_cut.py`` (WOR-2594): the cut of a relief POM decal
face along the host border of another object under it.

A host border is a chain of short host edges (a curved panel line is many of them). A decal face
is cut along the chain itself: the cut goes in at one point of the face boundary, through the
chain's corners that lie inside the face, and out at another boundary point. A cut along the
whole straight line of each border edge instead cuts the face once per edge; near a bend each
line passes a hair from the last cut and leaves wedges and corners a fraction of a millimetre
apart, which showed as dark marks in the relief.

``border_chains`` joins border edges into chains; ``fold_back_tracks`` drops the parts of a
chain's path that go out and back the same way; ``cut_runs`` yields the runs of a chain across
a polygon (both 2D, in the face plane), each one cut.
"""

from __future__ import annotations

from dataclasses import dataclass
from typing import Iterator, Optional, Sequence, TypeVar

Point = tuple[float, float]
T = TypeVar("T")


@dataclass(frozen=True)
class BoundaryPoint:
    """A point on polygon edge ``edge`` (from corner ``edge`` to the next), ``t`` along it."""

    edge: int
    t: float
    point: Point


@dataclass(frozen=True)
class Run:
    """One cut: in at ``start``, through chain points ``inner`` (indices), out at ``end``.
    ``span``: where ``start`` and ``end`` lie on the chain, as a point index plus the part of
    the way to the next point (2.25: a quarter of the way from point 2 to point 3)."""

    start: BoundaryPoint
    inner: tuple[int, ...]
    end: BoundaryPoint
    span: tuple[float, float]


def border_chains(edges: Sequence[tuple[int, int]]) -> list[list[int]]:
    """Vertex chains of the border edges: a chain ends where a vertex has other than two
    border edges (an end or a junction); a closed loop comes back to its first vertex."""
    links: dict[int, list[int]] = {}
    for a, b in edges:
        links.setdefault(a, []).append(b)
        links.setdefault(b, []).append(a)
    used: set[frozenset[int]] = set()
    chains = []

    def walk(start: int, nxt: int) -> list[int]:
        chain, current = [start], nxt
        used.add(frozenset((start, current)))
        while True:
            chain.append(current)
            if len(links[current]) != 2 or current == start:
                return chain
            following = [v for v in links[current] if frozenset((current, v)) not in used]
            if not following:
                return chain
            used.add(frozenset((current, following[0])))
            current = following[0]

    for vertex in links:
        if len(links[vertex]) != 2:
            for nxt in links[vertex]:
                if frozenset((vertex, nxt)) not in used:
                    chains.append(walk(vertex, nxt))
    for vertex in links:
        for nxt in links[vertex]:
            if frozenset((vertex, nxt)) not in used:
                chains.append(walk(vertex, nxt))
    return chains


def fold_back_tracks(points: Sequence[T]) -> list[T]:
    """The chain path without the parts that go back the way they came.

    A chain joins border edges by vertex; through duplicate vertices (a seam) it can go out to
    a point and back along the same edges. That spike encloses nothing, so it is no cut, and a
    face cut along it folds over itself: the next pass folded it back, without end (WOR-2522).
    A point equal to the one before is dropped; a point equal to the one two back ends a spike.
    """
    kept: list[T] = []
    for point in points:
        if kept and tuple(point) == tuple(kept[-1]):
            continue
        if len(kept) > 1 and tuple(point) == tuple(kept[-2]):
            kept.pop()
            continue
        kept.append(point)
    return kept


def _sub(a: Point, b: Point) -> Point:
    return (a[0] - b[0], a[1] - b[1])


def _cross(a: Point, b: Point) -> float:
    return a[0] * b[1] - a[1] * b[0]


def _distance(a: Point, b: Point) -> float:
    return ((a[0] - b[0]) ** 2 + (a[1] - b[1]) ** 2) ** 0.5


def _on_boundary(polygon: Sequence[Point], p: Point, eps: float) -> Optional[BoundaryPoint]:
    best = None
    for i, a in enumerate(polygon):
        b = polygon[(i + 1) % len(polygon)]
        ab = _sub(b, a)
        length2 = ab[0] ** 2 + ab[1] ** 2
        if length2 == 0.0:
            continue
        t = min(1.0, max(0.0, ((p[0] - a[0]) * ab[0] + (p[1] - a[1]) * ab[1]) / length2))
        foot = (a[0] + ab[0] * t, a[1] + ab[1] * t)
        gap = _distance(p, foot)
        if gap <= eps and (best is None or gap < best[0]):
            best = (gap, BoundaryPoint(i, t, foot))
    return None if best is None else best[1]


def _inside(polygon: Sequence[Point], p: Point) -> bool:
    inside = False
    for i, a in enumerate(polygon):
        b = polygon[(i + 1) % len(polygon)]
        if (a[1] > p[1]) != (b[1] > p[1]):
            x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1])
            if p[0] < x:
                inside = not inside
    return inside


def _crossings(polygon: Sequence[Point], p: Point, q: Point, eps: float) -> list[tuple[float, BoundaryPoint]]:
    """(part of the way from p, point) where segment p-q crosses the polygon boundary, in
    order from p, not at p or q."""
    found = []
    pq = _sub(q, p)
    for i, a in enumerate(polygon):
        b = polygon[(i + 1) % len(polygon)]
        ab = _sub(b, a)
        denominator = _cross(pq, ab)
        if denominator == 0.0:
            continue
        ap = _sub(a, p)
        s = _cross(ap, ab) / denominator
        t = _cross(ap, pq) / denominator
        if 0.0 <= s <= 1.0 and 0.0 <= t <= 1.0:
            point = (p[0] + pq[0] * s, p[1] + pq[1] * s)
            if _distance(point, p) > eps and _distance(point, q) > eps:
                found.append((s, BoundaryPoint(i, t, point)))
    found.sort(key=lambda item: item[0])
    return found


def _crosses_itself(line: Sequence[Point], eps: float) -> bool:
    """True when two segments of the open line that are not next to each other cross. A touch
    within ``eps`` of a segment end is no crossing."""
    for i in range(len(line) - 1):
        for j in range(i + 2, len(line) - 1):
            a, b, c, d = line[i], line[i + 1], line[j], line[j + 1]
            ab, cd, ac = _sub(b, a), _sub(d, c), _sub(c, a)
            denominator = _cross(ab, cd)
            if denominator == 0.0:
                continue
            s, t = _cross(ac, cd) / denominator, _cross(ac, ab) / denominator
            if 0.0 <= s <= 1.0 and 0.0 <= t <= 1.0:
                point = (a[0] + ab[0] * s, a[1] + ab[1] * s)
                if all(_distance(point, end) > eps for end in (a, b, c, d)):
                    return True
    return False


def cut_runs(polygon: Sequence[Point], path: Sequence[Optional[Point]], eps: float) -> Iterator[Run]:
    """The runs of ``path`` across ``polygon``: between two boundary points, through the
    interior only. A ``None`` path point (too far from the face) breaks the path. A run along
    the boundary (an earlier cut) is no cut. ``eps``: the boundary tolerance.

    As the exporter's ``cut_runs`` (``decal_host_cut_path.rs``): a closed path (its last point is
    its first) has no end, so a run goes on past that point (WOR-3689, WOR-3766). A run that
    crosses itself, or that goes back out where it came in, is no cut: each later pass would cut
    its parts again, without end (WOR-2550)."""
    # (kind, value, place on the chain): ("in", index, index) | ("out", None, index) |
    # ("on", BoundaryPoint, index plus the part of the way to the next point)
    events: list[tuple[str, object, float]] = []

    def point_event(index: int) -> tuple[str, object, float]:
        p = path[index]
        if p is None:
            return ("out", None, index)
        on = _on_boundary(polygon, p, eps)
        if on is not None:
            return ("on", on, index)
        return ("in", index, index) if _inside(polygon, p) else ("out", None, index)

    for index in range(len(path)):
        events.append(point_event(index))
        if index + 1 < len(path) and path[index] is not None and path[index + 1] is not None:
            events += [
                ("on", crossing, index + s) for s, crossing in _crossings(polygon, path[index], path[index + 1], eps)
            ]
    if len(path) > 2 and path[0] is not None and path[0] == path[-1]:
        # Start where the ring is not inside, and go round to that place again.
        first = next((i for i, event in enumerate(events) if event[0] != "in"), 0)
        if first:
            events = events[first:] + events[1:first + 1]

    start: Optional[BoundaryPoint] = None
    start_at = 0.0
    inner: list[int] = []
    for kind, value, at in events:
        if kind == "out":
            start, inner = None, []
        elif kind == "in":
            if start is not None:
                inner.append(value)  # type: ignore[arg-type]
        else:
            end: BoundaryPoint = value  # type: ignore[assignment]
            apart = start is not None and _distance(start.point, end.point) > eps
            if apart:
                middle = ((start.point[0] + end.point[0]) / 2, (start.point[1] + end.point[1]) / 2)
                through = inner or (_inside(polygon, middle) and _on_boundary(polygon, middle, eps) is None)
                if through and not _crosses_itself([start.point, *(path[k] for k in inner), end.point], eps):
                    yield Run(start, tuple(inner), end, (start_at, at))
            if start is None or apart or inner:
                start, start_at, inner = end, at, []
