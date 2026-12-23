"""Cut relief POM decal faces along the host border of another object under them (WOR-2594).

The exporter cuts a POM decal face along the host borders of its own mesh, and each part binds
to the host under it (``docs/decomposed-export-contract.md``, "Decal host split", WOR-2527): in
the game a mesh decal blends per pixel over the surface under it. It sees one mesh at a time,
so a face that lies half over another object (the Aurora Mk2 lens frame, in a hole of the
wing panel the decal strip lies on) stays whole, and ``relief_pom_host_foreign`` bound it by
the one point at its centre: the wing paint over the frame, a jagged step along its edge.

``cut_at_foreign_borders`` cuts such a face along the border of each other object whose host
lies under one of its sample points, by the same rule as the exporter: a host border is a host
edge with one host face, or with host faces of different materials; edges are matched by
position, so a UV or normal seam (vertex copies at one position) inside one material is no
border; border edges join into chains (``relief_pom_host_cut_path``), and a face is cut along
each chain run that crosses it within its decal-to-host gap (``band``, WOR-2554). The cut
interpolates the face's own corner values (UVs, colour, the host layers), and the authored
corner normals ride through it as vectors (``bmesh`` would interpolate their encoded form,
WOR-2488). Idempotent: a chain that runs along a face's boundary (an earlier cut) does not cut
it again. The mesh is copied first when it is linked or shared, and only when a face is cut.
Blender only (``bmesh``, ``mathutils``).

- ``cut_at_foreign_borders(obj, across, meshes, host_slots, cache)`` -> number of cuts.
- ``Borders``: one object's host border in world space, read once per pass (``cache``) with
  array reads; only the edges near the faces to cut become ray walls.
"""

from __future__ import annotations

from typing import Any, NamedTuple

from ..relief_pom_host_cut_path import Run, border_chains, cut_runs, fold_back_tracks

#: A chain point nearer than this to a decal face's boundary counts as on it, relative to the
#: size of the decal face (so a second run does not cut slivers along the first cut).
_ON_PLANE = 1e-4

#: Relative step of a float32 value (Blender stores positions as float32): a cut corner is
#: rounded by up to half a step on each axis (WOR-2522).
_FLOAT32_STEP = 2.0**-23

#: Loop layer that carries the authored corner normals through the cut.
_NORMAL_LAYER = "starbreaker_split_corner_normal"


class Borders(NamedTuple):
    """The host border of one object, world space: border vertex positions (N x 3), border
    edges as rows of two position indices, the unit host normal of each edge, and the edges
    joined into chains of position indices (``border_chains``)."""

    points: Any
    edges: Any
    normals: Any
    chains: list[list[int]]


def _borders(other: Any, slots: dict[int, Any]) -> Borders:
    """The host border of ``other`` in world space. Vertices at one position are one. Array
    reads: a hull mesh has hundreds of thousands of faces, and many decal objects lie on it."""
    import numpy as np

    mesh = other.data
    count = len(mesh.polygons)
    materials = np.empty(count, np.int32)
    mesh.polygons.foreach_get("material_index", materials)
    polygons = np.flatnonzero(np.isin(materials, list(slots)))
    if not len(polygons):
        return Borders(np.empty((0, 3)), np.empty((0, 2), np.int64), np.empty((0, 3)), [])
    starts, totals = np.empty(count, np.int32), np.empty(count, np.int32)
    mesh.polygons.foreach_get("loop_start", starts)
    mesh.polygons.foreach_get("loop_total", totals)
    loop_vertex = np.empty(len(mesh.loops), np.int32)
    mesh.loops.foreach_get("vertex_index", loop_vertex)
    co = np.empty(3 * len(mesh.vertices), np.float32)
    mesh.vertices.foreach_get("co", co)
    positions, weld = np.unique(co.reshape(-1, 3), axis=0, return_inverse=True)
    weld = weld.ravel()
    total = totals[polygons]
    first = np.repeat(starts[polygons], total)
    corner = np.arange(total.sum()) - np.repeat(np.cumsum(total) - total, total)
    a = weld[loop_vertex[first + corner]]
    b = weld[loop_vertex[first + (corner + 1) % np.repeat(total, total)]]
    owner = np.repeat(polygons, total)
    keep = a != b
    pairs = np.sort(np.stack([a[keep], b[keep]], axis=1), axis=1)
    owner = owner[keep]
    edges, side, sides = np.unique(pairs, axis=0, return_inverse=True, return_counts=True)
    side = side.ravel()
    lowest = np.full(len(edges), np.iinfo(np.int32).max)
    highest = np.full(len(edges), -1)
    np.minimum.at(lowest, side, materials[owner])
    np.maximum.at(highest, side, materials[owner])
    face_normals = np.empty(3 * count, np.float32)
    mesh.polygon_normals.foreach_get("vector", face_normals)
    normals = np.zeros((len(edges), 3))
    np.add.at(normals, side, face_normals.reshape(-1, 3)[owner])
    matrix = np.array(other.matrix_world)
    normals = normals @ np.linalg.inv(matrix[:3, :3])  # by the inverse transpose
    length = np.linalg.norm(normals, axis=1)
    border = ((sides == 1) | (lowest != highest)) & (length > 0.0)
    edges, normals = edges[border], normals[border] / length[border, None]
    used, edges = np.unique(edges, return_inverse=True)
    edges = edges.reshape(-1, 2)
    points = positions[used].astype(np.float64) @ matrix[:3, :3].T + matrix[:3, 3]
    return Borders(points, edges, normals, border_chains([tuple(map(int, e)) for e in edges]))


def _near(faces: list[Any], points: Any, edges: Any, normals: Any, height: float) -> dict[int, set[int]]:
    """Position in ``faces`` -> the border edges (rows of ``edges``) whose wall meets the face.
    Each border edge stands as a wall on the host surface, ``height`` on each side, so a decal
    face that floats over the border meets it; ``cut_runs`` checks each within the face's own
    band. Only the edges in the box of the faces, grown by ``height``, become walls."""
    import numpy as np
    from mathutils.bvhtree import BVHTree  # Blender only

    corners = np.array([tuple(v.co) for face in faces for v in face.verts])
    low, high = corners.min(axis=0) - height, corners.max(axis=0) + height
    ends = points[edges]
    rows = np.flatnonzero(((ends.max(axis=1) >= low) & (ends.min(axis=1) <= high)).all(axis=1))
    if not len(rows):
        return {}
    rise = normals[rows] * height
    start, end = ends[rows, 0], ends[rows, 1]
    walls = np.stack([start - rise, end - rise, end + rise, start + rise], axis=1).reshape(-1, 3)
    quads = np.arange(4 * len(rows)).reshape(-1, 4)
    triangles = np.concatenate([quads[:, [0, 1, 2]], quads[:, [0, 2, 3]]], axis=1).reshape(-1, 3)
    tree = BVHTree.FromPolygons(walls.tolist(), triangles.tolist(), all_triangles=True)
    decal_points, decal_polygons = [], []
    for face in faces:
        decal_polygons.append(tuple(range(len(decal_points), len(decal_points) + len(face.verts))))
        decal_points += [v.co.copy() for v in face.verts]
    near: dict[int, set[int]] = {}
    for face_index, wall_index in BVHTree.FromPolygons(decal_points, decal_polygons).overlap(tree):
        near.setdefault(face_index, set()).add(int(rows[wall_index // 2]))
    return near


def _face_size(face: Any) -> float:
    """The largest corner-to-corner distance (the exporter's ``face_diameter``, WOR-2548)."""
    return max((a.co - b.co).length for a in face.verts for b in face.verts)


def _on_boundary_tolerance(face: Any, size: float) -> float:
    """How near to the face boundary a chain point counts as on it: ``_ON_PLANE`` of the face
    size, never finer than the float32 rounding of the stored corners (WOR-2522)."""
    largest = max(abs(c) for vert in face.verts for c in vert.co)
    return max(_ON_PLANE * size, 3.0**0.5 * _FLOAT32_STEP * largest)


def _face_vertex(face_verts: list[Any], edge: int, t: float, eps: float) -> Any | None:
    """The face corner at the boundary point, or None when the edge must be split there."""
    a, b = face_verts[edge], face_verts[(edge + 1) % len(face_verts)]
    length = (b.co - a.co).length
    if t * length <= eps:
        return a
    if (1.0 - t) * length <= eps:
        return b
    return None


def _cut_along(bmesh: Any, face: Any, run: Run, chain: list[Any], eps: float) -> list[Any]:
    """Cut the face along one run; return both parts, or the face alone when it cannot."""
    verts, edges = list(face.verts), [loop.edge for loop in face.loops]
    ends = [run.start, run.end]
    found = [_face_vertex(verts, point.edge, point.t, eps) for point in ends]
    if all(vert is None for vert in found) and run.start.edge == run.end.edge:
        # Both on one edge: split at the far point first, then the near one on the part left.
        near, far = sorted((0, 1), key=lambda i: ends[i].t)
        a = verts[ends[far].edge]
        _edge, found[far] = bmesh.utils.edge_split(edges[ends[far].edge], a, ends[far].t)
        part = next(edge for edge in a.link_edges if found[far] in edge.verts)
        _edge, found[near] = bmesh.utils.edge_split(part, a, ends[near].t / ends[far].t)
    else:
        for i, point in enumerate(ends):
            if found[i] is None:
                _edge, found[i] = bmesh.utils.edge_split(edges[point.edge], verts[point.edge], point.t)
    va, vb = found
    normal, origin = face.normal, face.verts[0].co
    coords = [chain[k] - normal * normal.dot(chain[k] - origin) for k in run.inner]
    if va is vb or (not coords and any(vb in edge.verts for edge in va.link_edges if face in edge.link_faces)):
        return [face]
    other, _loop = bmesh.utils.face_split(face, va, vb, coords=coords)
    return [face] if other is None else [face, other]


def _within(heights: list[float], at: float, reach: float) -> bool:
    """Whether the chain is within ``reach`` of the face plane at ``at`` (a point index plus
    the part of the way to the next point; the height is linear between points)."""
    index = min(int(at), len(heights) - 1)
    part = at - index
    height = heights[index] if part == 0.0 else heights[index] * (1.0 - part) + heights[index + 1] * part
    return abs(height) <= reach


def _cut_once(bmesh: Any, face: Any, chain: list[Any], band: float) -> list[Any] | None:
    """Cut the face along the first run of the chain across it that lies within ``band`` of
    its plane where it crosses the face (at both boundary points and each chain point inside):
    a chain point far from the plane outside the face does not stop a run (WOR-2650, a border
    that curves away just past the face). None when no run crosses it."""
    normal = face.normal
    if normal.length == 0.0:
        return None
    origin, size = face.verts[0].co.copy(), _face_size(face)
    u = normal.orthogonal().normalized()
    v = normal.cross(u)

    def flat(p: Any) -> tuple[float, float]:
        return ((p - origin).dot(u), (p - origin).dot(v))

    polygon = [flat(vert.co) for vert in face.verts]
    eps = _on_boundary_tolerance(face, size)
    heights = [normal.dot(p - origin) for p in chain]
    reach = band + eps
    for run in cut_runs(polygon, [flat(p) for p in chain], eps):
        if not all(_within(heights, at, reach) for at in (*run.span, *run.inner)):
            continue
        parts = _cut_along(bmesh, face, run, chain, eps)
        if len(parts) == 2:
            return parts
    return None


def _chains(obj: Any, others: set[int], meshes: list[Any], host_slots: list[dict[int, Any]],
            faces: dict[int, Any], wanted: dict[int, set[int]], height: float,
            cache: dict[int, Borders]) -> dict[int, list[list[Any]]]:
    """Decal face -> the point chains (in ``obj``'s space) of the other objects' host borders
    whose wall meets it. ``wanted`` gives the other objects of each face; ``cache`` holds the
    border of each other object read so far."""
    import numpy as np
    from mathutils import Vector  # Blender only

    to_local = np.array(obj.matrix_world.inverted())
    out: dict[int, list[list[Any]]] = {}
    for number in sorted(others):
        mine = [face for face in sorted(faces) if number in wanted[face]]
        if number not in cache:
            cache[number] = _borders(meshes[number], host_slots[number])
        border = cache[number]
        if not len(border.edges) or not mine:
            continue
        points = border.points @ to_local[:3, :3].T + to_local[:3, 3]
        normals = border.normals @ np.linalg.inv(to_local[:3, :3])
        normals /= np.linalg.norm(normals, axis=1)[:, None]
        near = _near([faces[f] for f in mine], points, border.edges, normals, height)
        if not near:
            continue
        chain_of_edge = {
            frozenset(pair): index for index, chain in enumerate(border.chains) for pair in zip(chain, chain[1:])
        }
        for position, rows in near.items():
            found = sorted({chain_of_edge[frozenset(map(int, border.edges[row]))] for row in rows})
            out.setdefault(mine[position], []).extend(
                fold_back_tracks([Vector(points[i]) for i in border.chains[c]]) for c in found
            )
    return out


def cut_at_foreign_borders(obj: Any, across: dict[int, tuple[set[int], float]], meshes: list[Any],
                           host_slots: list[dict[int, Any]], cache: dict[int, Borders]) -> int:
    """Cut the decal faces of ``across`` (face -> (other object numbers, band in ``obj``'s
    space)) along those objects' host borders; return the number of cuts. ``cache`` keeps each
    other object's border between calls. Face indices change when a face is cut."""
    import bmesh  # Blender only: the stub suite imports this module

    mesh = obj.data
    bm = bmesh.new()
    bm.from_mesh(mesh)
    bm.faces.ensure_lookup_table()
    faces = {index: bm.faces[index] for index in across}
    others = set().union(*(numbers for numbers, _band in across.values()))
    wanted = {index: numbers for index, (numbers, _band) in across.items()}
    # As high as ``_cut_once`` accepts: with an even gap a wall of the bare band only touches the face.
    height = max(
        band + _on_boundary_tolerance(faces[index], _face_size(faces[index])) for index, (_numbers, band) in across.items()
    )
    chains = _chains(obj, others, meshes, host_slots, faces, wanted, height, cache)
    layer = None
    if chains and mesh.has_custom_normals:
        layer = bm.loops.layers.float_vector.new(_NORMAL_LAYER)
        corner = mesh.corner_normals
        for face in bm.faces:
            for loop, index in zip(face.loops, mesh.polygons[face.index].loop_indices):
                loop[layer] = corner[index].vector
    cuts = 0
    for index, face_chains in sorted(chains.items()):
        band, parts, pending = across[index][1], [faces[index]], list(face_chains)
        while pending:
            for part in parts:
                cut = _cut_once(bmesh, part, pending[0], band)
                if cut is not None:
                    parts = [p for p in parts if p is not part] + cut
                    cuts += 1
                    break
            else:
                pending.pop(0)
    if cuts:
        if mesh.library is not None or mesh.users > 1:  # the edit reaches this object only (WOR-1367)
            obj.data = mesh = mesh.copy()
        bm.to_mesh(mesh)
        mesh.update()
        if layer is not None:
            vectors = mesh.attributes[_NORMAL_LAYER]
            mesh.normals_split_custom_set([value.vector.normalized() for value in vectors.data])
            mesh.attributes.remove(mesh.attributes[_NORMAL_LAYER])
    bm.free()
    return cuts
