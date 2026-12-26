"""Reference results of Blender's ``mathutils.bvhtree`` for ``src/blender_bvh/tests.rs``.

    blender -b --factory-startup --python-exit-code 1 --python blender_bvh_fixture.py -- <out file>

The geometry and the queries are not in the file: both sides make them from the same small random
number generator (``Lcg``), with the same float64 steps, and round to float32 at the end. So a change
here needs the same change in ``tests.rs``. The file has, for each case:

    case <kind> <count> <seed>
    fan <polygon> <corner digits, three per triangle>     (polygons with more than three corners)
    ray|nearest|range <query> <words>                     the first queries in full
    rays|nearests|ranges <hash of each block of 100 queries> ...
    overlap <pairs> <hash> <first pairs>                  with the case before it

A word is the 8-digit hex of a float32's bits or of an integer. A hit is index, location, normal,
distance; ``-`` is no hit. The hash is FNV-1a over the words.
"""
import struct
import sys

import bpy
from mathutils.bvhtree import BVHTree

FULL = 8  # queries in full, per case and method
BLOCK = 100
RAYS, NEARESTS, RANGES = 1500, 800, 300
RAY_DISTANCE_MAX = 3.4028234663852886e38
NEAREST_DISTANCE_MAX = 1.844674352395373e19
SIZES = (0.01, 0.05, 0.25, 1.0, 5.0)
# Flat outlines: triangle, pentagon, concave hexagon, star, and one with too few corners. No square:
# the mesh, which gives the triangles of a polygon, does not use the polygon fill for four corners.
OUTLINES = (
    ((0, 0), (4, 0), (1, 3)),
    ((0, 0), (4, 0), (5, 3), (2, 5), (-1, 3)),
    ((0, 0), (4, 0), (4, 1), (1, 1), (1, 4), (0, 4)),
    ((0, 0), (2, 1), (4, 0), (3, 2), (4, 4), (2, 3), (0, 4), (1, 2)),
    ((0, 0), (1, 0)),
)
# (kind, count, seed, overlap with the case before it)
CASES = (
    ("soup", 1, 11, False), ("soup", 2, 12, False), ("soup", 3, 13, False), ("soup", 4, 14, False),
    ("soup", 5, 15, False), ("soup", 13, 16, False), ("soup", 200, 17, False), ("soup", 5000, 18, False),
    ("dense", 13, 21, False), ("dense", 300, 22, True), ("dense", 2000, 23, True),
    ("copies", 5, 31, False), ("copies", 13, 32, True), ("copies", 200, 33, True), ("copies", 5000, 34, False),
    ("grid", 4, 41, False), ("grid", 16, 42, False),
    ("polygons", 1, 51, True), ("polygons", 40, 52, True), ("polygons", 300, 53, True), ("dense", 1, 54, True),
    ("dense", 1000, 55, False), ("polygons", 200, 56, True),
)


def f32(value):
    return struct.unpack("<f", struct.pack("<f", value))[0]


def word(value):
    return struct.unpack("<I", struct.pack("<f", value))[0]


class Lcg:
    def __init__(self, seed):
        self.state = seed

    def next(self):
        self.state = (self.state * 1664525 + 1013904223) & 0xFFFFFFFF
        return self.state >> 8

    def below(self, count):
        return self.next() % count

    def unit(self):
        return self.next() / 16777216.0

    def signed(self):
        return self.unit() * 2.0 - 1.0

    def vector(self, size):
        return [self.signed() * size for _ in range(3)]


def geometry(kind, count, rng):
    """(points, faces) of a case."""
    points, faces = [], []
    if kind in ("soup", "dense"):
        region = 100.0 if kind == "soup" else 5.0
        for number in range(count):
            centre, size = rng.vector(region), SIZES[rng.below(5)]
            for _ in range(3):
                offset = rng.vector(size)
                points.append([c + o for c, o in zip(centre, offset)])
            faces.append((3 * number, 3 * number + 1, 3 * number + 2))
    elif kind == "copies":
        # A few triangles on shared points, each many times, from each corner and in both windings.
        points = [rng.vector(4.0) for _ in range(count // 4 + 4)]
        for _ in range(count):
            first, turn, flip = rng.below(count // 4 + 2), rng.below(3), rng.below(2)
            face = [first + (turn + corner) % 3 for corner in range(3)]
            faces.append(tuple(reversed(face)) if flip else tuple(face))
    elif kind == "grid":
        # Three square grids, one across each axis; the cells are 0.5 wide.
        for axis in range(3):
            base = len(points)
            for i in range(count + 1):
                for j in range(count + 1):
                    point = [0.0, 0.0, 0.0]
                    point[axis], point[(axis + 1) % 3], point[(axis + 2) % 3] = float(axis), i * 0.5, j * 0.5
                    points.append(point)
            for i in range(count):
                for j in range(count):
                    a = base + i * (count + 1) + j
                    b, c, d = a + count + 1, a + count + 2, a + 1
                    faces += [(a, b, c), (a, c, d)]
    else:
        for _ in range(count):
            outline = OUTLINES[rng.below(5)]
            centre, across, up = rng.vector(4.0), rng.vector(1.0), rng.vector(1.0)
            faces.append(tuple(range(len(points), len(points) + len(outline))))
            for x, y in outline:
                bend = rng.vector(0.02)
                points.append([c + a * x + u * y + b for c, a, u, b in zip(centre, across, up, bend)])
    return [[f32(c) for c in point] for point in points], faces


def aim(points, faces, rng):
    """A point on a face: inside it, a corner, the middle of an edge, or near a corner."""
    face = faces[rng.below(len(faces))]
    a, b = points[face[0]], points[face[1]]
    c = points[face[2]] if len(face) > 2 else b
    mode = rng.below(4)
    if mode == 0:
        u, v = rng.unit(), rng.unit() * 0.5
        return [p + (q - p) * u * 0.5 + (r - p) * v for p, q, r in zip(a, b, c)]
    if mode == 1:
        return list(b)
    if mode == 2:
        return [(p + q) * 0.5 for p, q in zip(a, c)]
    return [p + o for p, o in zip(a, rng.vector(1.0))]


def ray(points, faces, rng):
    target = aim(points, faces, rng)
    if rng.below(2):
        axis, forward = rng.below(3), rng.below(2)
        direction = [0.0, 0.0, 0.0]
        direction[axis] = 1.0 if forward else -1.0
    else:
        direction = rng.vector(3.0)
    step = float(rng.below(4)) * 2.5
    origin = [t - d * step for t, d in zip(target, direction)]
    distance = rng.unit() * 12.0 if rng.below(3) == 0 else RAY_DISTANCE_MAX
    return origin, direction, distance


def near(points, faces, rng):
    target, size = aim(points, faces, rng), SIZES[rng.below(5)]
    return [t + o for t, o in zip(target, rng.vector(size))]


def hit_words(hit):
    location, normal, index, distance = hit
    if index is None:
        return None
    return [index, *map(word, location), *map(word, normal), word(distance)]


def fnv(words):
    value = 0x811C9DC5
    for item in words:
        value = ((value ^ item) * 0x01000193) & 0xFFFFFFFF
    return value


def text(words):
    return " ".join(f"{item:08x}" for item in words)


def fans(points, faces):
    """The triangles of each polygon with more than three corners, from a mesh: it calls the same
    polygon fill on the same flat corners as ``FromPolygons``."""
    solid = [number for number, face in enumerate(faces) if len(face) > 2]
    mesh = bpy.data.meshes.new("fans")
    mesh.from_pydata(points, [], [faces[number] for number in solid])
    mesh.calc_loop_triangles()
    found = {}
    for triangle in mesh.loop_triangles:
        start = mesh.polygons[triangle.polygon_index].loop_start
        corners = "".join(str(loop - start) for loop in triangle.loops)
        found[solid[triangle.polygon_index]] = found.get(solid[triangle.polygon_index], "") + corners
    bpy.data.meshes.remove(mesh)
    return [f"fan {number} {corners}" for number, corners in found.items() if len(faces[number]) > 3]


def main(out):
    lines, last = [], None
    for kind, count, seed, overlaps in CASES:
        rng = Lcg(seed)
        points, faces = geometry(kind, count, rng)
        lines.append(f"case {kind} {count} {seed}")
        if kind == "polygons":
            lines += fans(points, faces)
        tree = BVHTree.FromPolygons(points, faces, all_triangles=kind != "polygons")

        def record(name, total, query):
            hashes, block = [], []
            for number in range(total):
                hits = query()
                if number < FULL:
                    shown = "-" if hits is None else text(hits)
                    lines.append(f"{name} {number} {shown}".rstrip())
                block += [0xFFFFFFFF] if hits is None else hits
                if (number + 1) % BLOCK == 0:
                    hashes.append(fnv(block))
                    block = []
            lines.append(f"{name}s {text(hashes)}")

        def one_ray():
            return hit_words(tree.ray_cast(*ray(points, faces, rng)))

        def one_nearest():
            origin = near(points, faces, rng)
            distance = rng.unit() * 2.0 if rng.below(2) else NEAREST_DISTANCE_MAX
            return hit_words(tree.find_nearest(origin, distance))

        def one_range():
            origin = near(points, faces, rng)
            hits = tree.find_nearest_range(origin, rng.unit() * (3.0 if kind == "soup" else 0.5))
            return [len(hits)] + [item for hit in hits for item in hit_words(hit)]

        record("ray", RAYS, one_ray)
        record("nearest", NEARESTS, one_nearest)
        record("range", RANGES, one_range)
        if overlaps:
            pairs = sorted(tree.overlap(last))
            assert len(pairs) == len(set(pairs))
            words = [item for pair in pairs for item in pair]
            shown = " ".join(f"{a}:{b}" for a, b in pairs[:10])
            lines.append(f"overlap {len(pairs)} {fnv(words):08x} {shown}".rstrip())
        last = tree
    with open(out, "w", encoding="ascii") as file:
        file.write("\n".join(lines) + "\n")


main(sys.argv[sys.argv.index("--") + 1])
