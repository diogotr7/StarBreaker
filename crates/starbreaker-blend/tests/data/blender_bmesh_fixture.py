"""Blender reference for ``src/blender_mesh.rs`` and ``src/blender_bmesh.rs`` (fixture generator).

    blender -b --factory-startup --python-exit-code 1 --python blender_bmesh_fixture.py -- blender_bmesh.txt

Text: ``case <kind> <name>``, then one line per array (``<key> <values>``). A float is the
hex of its float32 bits, an integer is decimal.

- ``tess``: a mesh, its triangles, normals, triangle areas and centres.
- ``tess_custom``: the same with custom normals: triangles before and after
  ``polygon_normals`` was read (Blender projects n-gons with the cached normals).
- ``cut``: a mesh with layers (keys ``in.*``), edge and face splits (``op`` lines), the mesh
  after ``to_mesh`` (``out.*``) and the order of the links around its elements.
  ``op e <face> <corner> <end> <fac>`` splits the edge from that corner of the face, seen from
  its first (end 0) or second vertex; ``op f <face> <corner> <corner> <points>`` splits the
  face, and the new face gets the next number.
"""
import math
import random
import sys

import bmesh
import bpy
import numpy as np
from mathutils import Vector

rng = random.Random(3848)
lines = []


def floats(values):
    return " ".join(f"{bits:08x}" for bits in np.asarray(values, np.float32).ravel().view(np.uint32))


def ints(values):
    return " ".join(str(int(value)) for value in values)


def put(key, text):
    lines.append(f"{key} {text}".rstrip())


def read(collection, name, width, kind):
    values = np.empty(len(collection) * width, kind)
    collection.foreach_get(name, values)
    return values


# ---- tessellation and normals ----

def in_plane(flat, noise):
    """Points of a 2D polygon on a random plane, moved off it by up to ``noise``."""
    normal = Vector([rng.gauss(0, 1) for _ in range(3)]).normalized()
    if rng.random() < 0.2:
        normal = Vector((0, 0, rng.choice((-1, 1))))
    u = normal.orthogonal().normalized()
    v = normal.cross(u)
    origin = Vector([rng.uniform(-3, 3) for _ in range(3)])
    return [origin + u * x + v * y + normal * rng.uniform(-noise, noise) for x, y in flat]


def star(count, low):
    out = []
    for angle in sorted(rng.uniform(0, math.tau) for _ in range(count)):
        radius = rng.uniform(low, 2)
        out.append((radius * math.cos(angle), radius * math.sin(angle)))
    return out


def polygons():
    out = [[(rng.uniform(-2, 2), rng.uniform(-2, 2), rng.uniform(-2, 2)) for _ in range(3)] for _ in range(25)]
    out.append([(0, 0, 0), (1, 1, 1), (2, 2, 2)])
    out.append([(1, 2, 3)] * 3)
    square = [(-1, -1), (1, -1), (1, 1), (-1, 1)]
    for _ in range(8):
        out.append(in_plane([(x * rng.uniform(0.2, 2), y * rng.uniform(0.2, 2)) for x, y in square], 0))
        # Concave: one corner pulled over the diagonal of its neighbours.
        dart = list(square)
        corner = rng.randrange(4)
        dart[corner] = tuple(-c * rng.uniform(0.05, 0.9) for c in dart[corner])
        out.append(in_plane(dart, rng.choice((0, 0.1))))
        out.append(in_plane(square, 1.5))  # folded
    out.append([(0, 0, 0), (1, 0, 0), (2, 0, 0), (3, 0, 0)])
    out.append([(0, 0, 0), (2, 0, 0), (1, 0, 0), (1, 1, 0)])
    for count in range(5, 41):
        mode = count % 4
        if mode == 0:
            out.append(in_plane(star(count, 0.3), 0))
        elif mode == 1:
            out.append(in_plane(star(count, 0.8), 0.05))
        elif mode == 2:  # on a grid: straight and doubled corners
            out.append([(round(x * 4) / 4, round(y * 4) / 4, 0.5) for x, y in star(count, 0.5)])
        else:  # a comb
            flat = [(i * 0.5, (i % 2) * rng.uniform(0.5, 2)) for i in range(count - 2)]
            out.append(in_plane(flat + [(count * 0.5, -1), (-0.5, -1)], 0))
    for count in (5, 7, 11):  # crosses itself
        out.append(in_plane([(rng.uniform(-1, 1), rng.uniform(-1, 1)) for _ in range(count)], 0))
    out.append([(i, i, 0) for i in range(6)])
    return out


def sheet():
    """Bent grid with quads, triangles, a six-corner face, and a loose vertex."""
    at = lambda x, y: y * 5 + x
    verts = [(x + rng.uniform(-0.2, 0.2), y + rng.uniform(-0.2, 0.2), rng.uniform(-0.5, 0.5))
             for y in range(5) for x in range(5)]
    faces = []
    for y in range(4):
        for x in range(4):
            quad = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)]
            if (x, y) == (0, 0):
                faces.append([at(0, 0), at(1, 0), at(2, 0), at(2, 1), at(1, 1), at(0, 1)])
            elif (x, y) == (1, 0):
                continue
            elif (x + y) % 3 == 0:
                faces += [quad[:3], [quad[0], quad[2], quad[3]]]
            else:
                faces.append(quad)
    return verts + [(0.3, -2.0, 0.7)], faces


def new_mesh(verts, faces, edges=()):
    mesh = bpy.data.meshes.new("fixture")
    mesh.from_pydata([tuple(v) for v in verts], list(edges), faces)
    return mesh


def put_mesh(mesh, prefix=""):
    put(prefix + "positions", floats(read(mesh.vertices, "co", 3, np.float32)))
    put(prefix + "corner_verts", ints(read(mesh.loops, "vertex_index", 1, np.int32)))
    starts = list(read(mesh.polygons, "loop_start", 1, np.int32))
    put(prefix + "offsets", ints(starts + [len(mesh.loops)]))


def triangles(mesh):
    mesh.calc_loop_triangles()
    return ints(read(mesh.loop_triangles, "loops", 3, np.int32))


def tess(name, verts, faces):
    mesh = new_mesh(verts, faces)
    lines.append(f"case tess {name}")
    put_mesh(mesh)
    put("triangles", triangles(mesh))
    put("areas", floats(read(mesh.loop_triangles, "area", 1, np.float32)))
    put("centers", floats([tuple(triangle.center) for triangle in mesh.loop_triangles]))
    put("face_normal", floats(read(mesh.polygons, "normal", 3, np.float32)))
    put("polygon_normals", floats(read(mesh.polygon_normals, "vector", 3, np.float32)))
    put("vertex_normals", floats(read(mesh.vertices, "normal", 3, np.float32)))


def set_custom_normals(mesh):
    mesh.normals_split_custom_set(
        [Vector((rng.gauss(0, 0.5), rng.gauss(0, 0.5), rng.gauss(1, 0.3))).normalized() for _ in mesh.loops])


def tess_custom(name, verts, faces):
    fresh, read_first = (new_mesh(verts, faces) for _ in range(2))
    state = rng.getstate()
    for mesh in (fresh, read_first):
        rng.setstate(state)  # the same normals on both
        set_custom_normals(mesh)
    lines.append(f"case tess_custom {name}")
    put_mesh(fresh)
    put("corner_normals", floats(read(read_first.corner_normals, "vector", 3, np.float32)))
    put("polygon_normals", floats(read(read_first.polygon_normals, "vector", 3, np.float32)))
    put("vertex_normals", floats(read(read_first.vertices, "normal", 3, np.float32)))
    put("triangles_fresh", triangles(fresh))
    put("triangles_after_normals", triangles(read_first))


# ---- cuts ----

def add_layers(mesh, custom):
    corners = len(mesh.loops)
    for i in range(2):
        uv = mesh.uv_layers.new(name=f"UV{i}", do_init=False)
        uv.data.foreach_set("uv", [rng.uniform(-2, 2) for _ in range(2 * corners)])
    colour = mesh.color_attributes.new("ColourF", "FLOAT_COLOR", "CORNER")
    colour.data.foreach_set("color", [rng.uniform(0, 1.5) for _ in range(4 * corners)])
    colour = mesh.color_attributes.new("ColourB", "BYTE_COLOR", "CORNER")
    colour.data.foreach_set("color_srgb", [rng.randrange(256) / 255 for _ in range(4 * corners)])
    for name, domain in (("vfloat", "POINT"), ("efloat", "EDGE")):
        layer = mesh.attributes.new(name, "FLOAT", domain)
        layer.data.foreach_set("value", [rng.uniform(-1, 1) for _ in range(len(layer.data))])
    for _ in range(3):
        mesh.materials.append(bpy.data.materials.new("fixture"))
    for face in mesh.polygons:
        face.material_index = rng.randrange(3)
        face.use_smooth = rng.random() < 0.7
    for edge in mesh.edges:
        edge.use_edge_sharp = rng.random() < 0.2
        edge.use_seam = rng.random() < 0.2
    if custom:
        set_custom_normals(mesh)


def add_groups(obj):
    groups = [obj.vertex_groups.new(name=name) for name in "AB"]
    for vert in obj.data.vertices:
        for group in rng.sample(groups, rng.choice((0, 1, 2, 2))):
            group.add([vert.index], rng.choice((0.0, 1.0, rng.random(), rng.random())), "REPLACE")


def put_state(mesh, prefix, custom):
    put_mesh(mesh, prefix)
    put(prefix + "edges", ints(read(mesh.edges, "vertices", 2, np.int32)))
    put(prefix + "corner_edges", ints(read(mesh.loops, "edge_index", 1, np.int32)))
    put(prefix + "material_index", ints(read(mesh.polygons, "material_index", 1, np.int32)))
    for name in ("sharp_face", "sharp_edge", "uv_seam"):
        layer = mesh.attributes.get(name)
        put(prefix + name, ints([value.value for value in layer.data]) if layer else "")
    groups = [[(g.group, g.weight) for g in vert.groups] for vert in mesh.vertices]
    put(prefix + "group_counts", ints(map(len, groups)))
    put(prefix + "groups", ints(g for vert in groups for g, _weight in vert))
    put(prefix + "weights", floats([w for vert in groups for _group, w in vert]))
    for name, key, width in (("UV0", "vector", 2), ("UV1", "vector", 2), ("ColourF", "color", 4),
                             ("vfloat", "value", 1), ("efloat", "value", 1)):
        put(prefix + name, floats(read(mesh.attributes[name].data, key, width, np.float32)))
    srgb = read(mesh.attributes["ColourB"].data, "color_srgb", 4, np.float32)
    put(prefix + "ColourB", ints(np.rint(srgb * 255)))
    if custom:
        put(prefix + "custom_normal", ints(read(mesh.attributes["custom_normal"].data, "value", 2, np.int32)))


class Cutter:
    """Runs splits on a BMesh and writes each one down."""

    def __init__(self, bm):
        self.faces = list(bm.faces)

    def split_edge(self, face, corner, end, fac):
        loop = self.faces[face].loops[corner]
        vert = loop.vert if end == 0 else loop.link_loop_next.vert
        fac = float(np.float32(fac))
        put("op e", f"{face} {corner} {end} {floats([fac])}")
        return bmesh.utils.edge_split(loop.edge, vert, fac)[1]

    def split_face(self, face, va, vb, points):
        verts = list(self.faces[face].verts)
        a, b = verts.index(va), verts.index(vb)
        if a == b or (not points and (a - b) % len(verts) in (1, len(verts) - 1)):
            return False
        put("op f", f"{face} {a} {b} {floats([tuple(p) for p in points])}")
        self.faces.append(bmesh.utils.face_split(self.faces[face], va, vb, coords=points)[0])
        return True

    def point(self, face):
        """A point in the face, at times on its boundary or off its plane."""
        verts = [vert.co for vert in self.faces[face].verts]
        i = rng.randrange(len(verts))
        kind = rng.random()
        if kind < 0.1:
            return verts[i].copy()
        if kind < 0.25:
            return verts[i].lerp(verts[(i + 1) % len(verts)], rng.random())
        weights = [rng.random() ** 2 for _ in verts]
        point = sum((co * w for co, w in zip(verts, weights)), Vector()) / sum(weights)
        return point + self.faces[face].normal * (rng.uniform(-0.2, 0.2) if kind > 0.9 else 0.0)

    def cut(self):
        """The pattern of the add-on's ``_cut_along``: two boundary points, then the face."""
        face = rng.randrange(len(self.faces))
        count = len(self.faces[face].verts)
        if rng.random() < 0.25:  # both ends on one edge
            corner, near, far = rng.randrange(count), rng.uniform(0.1, 0.5), rng.uniform(0.55, 0.95)
            vb = self.split_edge(face, corner, 0, far)
            va = self.split_edge(face, corner, 0, near / far)
            if rng.random() < 0.5:
                va, vb = vb, va
            points = [self.point(face) for _ in range(rng.choice((1, 2, 3)))]
        else:
            corners = sorted(rng.sample(range(count), 2), reverse=True)
            ends = []
            for corner in corners:  # the later corner first, so the other keeps its number
                if rng.random() < 0.3:
                    ends.append(self.faces[face].verts[corner])
                else:
                    ends.append(self.split_edge(face, corner, rng.randrange(2), rng.choice((0.5, rng.random()))))
            if rng.random() < 0.5:
                ends.reverse()
            va, vb = ends
            points = [self.point(face) for _ in range(rng.choice((0, 0, 1, 1, 2, 4)))]
        self.split_face(face, va, vb, points)


def cut_case(name, verts, faces, cuts, custom, edges=(), script=None):
    mesh = new_mesh(verts, faces, edges)
    obj = bpy.data.objects.new(name, mesh)
    add_layers(mesh, custom)
    add_groups(obj)
    lines.append(f"case cut {name}")
    put_state(mesh, "in.", custom)
    bm = bmesh.new()
    bm.from_mesh(mesh)
    layer = bm.loops.layers.float_vector.new("vectors")
    vectors = []
    for face in bm.faces:
        for loop in face.loops:
            loop[layer] = Vector([rng.gauss(0, 1) for _ in range(3)])
            vectors.append(tuple(loop[layer]))
    put("in.vectors", floats(vectors))
    cutter = Cutter(bm)
    if script:
        script(cutter)
    for _ in range(cuts):
        cutter.cut()
    bm.to_mesh(mesh)
    mesh.update()
    put_state(mesh, "out.", custom)
    put("out.vectors", floats(read(mesh.attributes["vectors"].data, "vector", 3, np.float32)))
    put("out.bmesh_normals", floats([tuple(face.normal) for face in bm.faces]))
    for elements in (bm.verts, bm.edges, bm.faces):
        elements.index_update()
    put("out.vert_edges", ints(edge.index for vert in bm.verts for edge in vert.link_edges))
    put("out.edge_faces", ints(face.index for edge in bm.edges for face in edge.link_faces))
    put("out.attributes", " ".join(sorted(f"{a.name}:{a.domain}:{a.data_type}" for a in mesh.attributes)))
    put("out.triangles", triangles(mesh))
    bm.free()


def with_existing_edge(cutter):
    """The diagonal of face 0 is an edge of face 1: a split without points takes it."""
    verts = list(cutter.faces[0].verts)
    cutter.split_face(0, verts[0], verts[2], [])


def at_the_ends(cutter):
    """Splits at 0 and 1 copy an end; points on a corner and on an edge of the face."""
    cutter.split_edge(0, 0, 0, 0.0)
    cutter.split_edge(0, 2, 1, 1.0)
    verts = list(cutter.faces[0].verts)
    middle = verts[1].co.lerp(verts[2].co, 0.5)
    cutter.split_face(0, verts[0], verts[3], [verts[4].co.copy(), middle])


def grid(count):
    verts = [(x + rng.uniform(-0.2, 0.2), y + rng.uniform(-0.2, 0.2), rng.uniform(-0.1, 0.1))
             for y in range(count + 1) for x in range(count + 1)]
    at = lambda x, y: y * (count + 1) + x
    return verts, [[at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)] for y in range(count) for x in range(count)]


def fan(count):
    ring = [(2 * math.cos(math.tau * i / count), 2 * math.sin(math.tau * i / count), rng.uniform(-0.3, 0.3))
            for i in range(count)]
    return [(0, 0, 0.2)] + ring, [[0, i + 1, (i + 1) % count + 1] for i in range(count)]


out_file = sys.argv[sys.argv.index("--") + 1]
verts, faces = [], []
for polygon in polygons():
    faces.append(list(range(len(verts), len(verts) + len(polygon))))
    verts += polygon
tess("polygons", verts, faces)
tess("sheet", *sheet())
tess_custom("sheet", *sheet())
ngons = [in_plane(star(8, 0.3), 0.3) for _ in range(6)]
tess_custom("ngons", [p for polygon in ngons for p in polygon],
            [list(range(i * 8, i * 8 + 8)) for i in range(len(ngons))])
quad = [(0, 0, 0), (2, 0.1, 0), (2.2, 2, 0.1), (0.1, 1.9, 0)]
cut_case("one_split", quad, [[0, 1, 2, 3]], 0, False, script=lambda cutter: cutter.split_edge(0, 3, 0, 0.3))
cut_case("ends", quad + [(3, 1, 0)], [[0, 1, 2, 3], [1, 4, 2]], 0, True, script=at_the_ends)
cut_case("existing_edge", quad + [(1, 1, 2)], [[0, 1, 2, 3], [2, 0, 4]], 2, True, script=with_existing_edge)
cut_case("one_quad", quad, [[0, 1, 2, 3]], 10, True)
cut_case("grid", *grid(3), 10, True)
cut_case("grid_plain", *grid(2), 6, False)
cut_case("fan", *fan(6), 8, True)
ngon = [tuple(p) for p in in_plane(star(9, 0.7), 0)]
cut_case("ngon_and_loose", ngon + [(5, 5, 5), (6, 5, 5), (7, 7, 7)], [list(range(9))], 7, True, edges=[(9, 10)])

with open(out_file, "w", encoding="ascii") as file:
    file.write("\n".join(lines) + "\n")
print(f"{out_file}: {sum(map(len, lines)) + len(lines)} bytes, Blender {bpy.app.version_string}")
