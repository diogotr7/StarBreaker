"""Blender reference for per-corner custom normals (WOR-3848), read by
`src/custom_normals/corner/tests.rs`.

    blender -b --factory-startup --python-exit-code 1 --python corner_normals_fixture.py -- <out file>

Lines of the output (floats are the hex bits of a float32):
  n <xyz> <xyz>                  a vector and its Vector.normalized()
  mesh <name>                    then its `v`, `offsets`, `corner_vert` and `corner_edge` lines
  case <mesh>/<name>             one call of normals_split_custom_set on a new copy of the mesh
  edges_before, faces_before     the sharp_edge and sharp_face values before the call (one digit each)
  existing <x y>...              the custom_normal data before the call, if the mesh had it
  c <xyz> <x y> <xyz>            per corner: normal given, custom_normal data, corner_normals read back
  edges_after                    sharp_edge after the call; the end of the case
"""
import math
import random
import struct
import sys

import bpy
from mathutils import Vector

random.seed(3848)
lines = []


def bits(vector):
    return " ".join(struct.pack(">f", value).hex() for value in vector)


def single(vector):
    return struct.unpack("<3f", struct.pack("<3f", *vector))


def flags(values):
    return "".join("1" if value else "0" for value in values)


def grid(width, height, spacing=0.5):
    """Bumpy quads; every third one is cut in two triangles."""
    verts = [(x * spacing + random.uniform(-0.05, 0.05), y * spacing + random.uniform(-0.05, 0.05),
              0.25 * math.sin(1.3 * x + 0.8 * y) + random.uniform(-0.04, 0.04))
             for y in range(height + 1) for x in range(width + 1)]
    faces = []
    for y in range(height):
        for x in range(width):
            a = y * (width + 1) + x
            quad = (a, a + 1, a + width + 2, a + width + 1)
            faces += [(quad[0], quad[1], quad[2]), (quad[0], quad[2], quad[3])] if len(faces) % 3 == 2 else [quad]
    return verts, faces


def folded():
    """A sheet folded flat on itself, one with its back copied (opposite winding), a third face on
    one edge, and a neighbour of flipped winding."""
    verts = [(0, 0, 0), (1, 0, 0), (2, 0, 0), (0, 1, 0), (1, 1, 0), (2, 1, 0),  # the fold is the line x = 2
             (1, 0, 0.0001), (0, 0, 0.0001), (1, 1, 0.0001), (0, 1, 0.0001),
             (4, 0, 0), (5, 0, 0.1), (5, 1, 0), (4, 1, 0.2), (4.5, -1, 0.3), (4.5, -0.5, 1), (6, 0.5, 0.3)]
    faces = [(0, 1, 4, 3), (1, 2, 5, 4), (2, 6, 8, 5), (6, 7, 9, 8),
             (10, 11, 12, 13), (11, 10, 14), (10, 11, 15), (12, 11, 16)]
    # The same corners again with the opposite winding: both share all four edges.
    base = len(verts)
    verts += [(7, 0, 0), (8, 0, 0), (8, 1, 0.1), (7, 1, 0)]
    return verts, faces + [(base, base + 1, base + 2, base + 3), (base + 3, base + 2, base + 1, base)]


def cube():
    verts = [(x, y, z) for z in (-1, 1) for y in (-1, 1) for x in (-1, 1)]
    return verts, [(0, 2, 3, 1), (4, 5, 7, 6), (0, 1, 5, 4), (2, 6, 7, 3), (0, 4, 6, 2), (1, 3, 7, 5)]


def cut_faces():
    """Faces as a cut leaves them: n-gons, corners of 180 degrees in the middle of an edge, one
    concave face and a sliver."""
    verts = [(0, 0, 0), (1, 0, 0.1), (2, 0, 0), (3, 0, 0.2), (0, 1, 0.1), (1, 1, 0.3), (2, 1, 0.2), (3, 1, 0),
             (0, 2, 0), (1.5, 2, 0.1), (3, 2, 0.1), (1.5, 1, 0.25), (1, 0.5, 0.2), (0.4, 0.5, 0.12), (2, 1.00001, 0.2)]
    faces = [(0, 1, 12, 13), (0, 13, 12, 5, 4), (1, 2, 6, 11, 5, 12), (2, 3, 7, 6), (4, 5, 11, 9, 8),
             (11, 6, 14, 10, 9), (6, 7, 10, 14)]
    return verts, faces


def degenerate():
    """A face without area (its corners have no fan space) beside good ones, and a face that is too
    small for a normal."""
    verts = [(0, 0, 0), (1, 0, 0), (2, 0, 0), (1, 1, 0.2), (0, -1, 0.3), (2, -1, 0.1),
             (3, 0, 0), (3 + 1e-6, 0, 0), (3, 1e-6, 0), (4, 0, 0)]
    return verts, [(0, 1, 2), (0, 2, 3), (1, 0, 4), (2, 1, 5), (6, 7, 8), (7, 9, 8)]


def moved(shape, factors):
    verts, faces = shape
    return [tuple(c * f for c, f in zip(vert, factors)) for vert in verts], faces


def new_mesh(shape):
    mesh = bpy.data.meshes.new("fixture")
    mesh.from_pydata(shape[0], [], shape[1])
    mesh.update()
    mesh.shade_smooth()
    return mesh


def tag_values(mesh, name, count):
    attribute = mesh.attributes.get(name)
    return [False] * count if attribute is None else [item.value for item in attribute.data]


def custom_data(mesh):
    attribute = mesh.attributes.get("custom_normal")
    if attribute is None:
        return None
    assert (attribute.domain, attribute.data_type) == ("CORNER", "INT16_2D"), (attribute.domain, attribute.data_type)
    return [tuple(item.value) for item in attribute.data]


def corner_normals(mesh):
    return [tuple(normal.vector) for normal in mesh.corner_normals]


def unit(spread=1.0):
    return Vector([random.gauss(0, 1) * spread, random.gauss(0, 1) * spread, 1.0 + random.gauss(0, 1) * spread]).normalized()


def write_case(name, shape, given, edges=(), faces=(), first=None):
    mesh = new_mesh(shape)
    if first is not None:
        mesh.normals_split_custom_set(first)
    for edge in edges:
        mesh.edges[edge % len(mesh.edges)].use_edge_sharp = True
    for face in faces:
        mesh.polygons[face % len(mesh.polygons)].use_smooth = False
    existing = custom_data(mesh)
    assert (existing is None) == (first is None)
    lines.append(f"case {name}")
    lines.append("edges_before " + flags(tag_values(mesh, "sharp_edge", len(mesh.edges))))
    sharp_faces = tag_values(mesh, "sharp_face", len(mesh.polygons))
    lines.append("faces_before " + flags(sharp_faces))
    if existing is not None:
        lines.append("existing " + " ".join(f"{x} {y}" for x, y in existing))
    given = [single(normal) for normal in given]
    mesh.normals_split_custom_set(given)
    assert tag_values(mesh, "sharp_face", len(mesh.polygons)) == sharp_faces, "sharp_face changed"
    attribute = mesh.attributes.get("sharp_edge")
    assert attribute is not None and (attribute.domain, attribute.data_type) == ("EDGE", "BOOLEAN"), "no sharp_edge"
    for normal, data, read in zip(given, custom_data(mesh), corner_normals(mesh), strict=True):
        lines.append(f"c {bits(normal)} {data[0]} {data[1]} {bits(read)}")
    lines.append("edges_after " + flags(item.value for item in attribute.data))
    bpy.data.meshes.remove(mesh)


def write_mesh(name, shape):
    mesh = new_mesh(shape)
    corners = [loop.vertex_index for loop in mesh.loops]
    face_of = [face.index for face in mesh.polygons for _ in face.loop_indices]
    lines.append(f"mesh {name}")
    lines.extend("v " + bits(vert.co) for vert in mesh.vertices)
    lines.append("offsets " + " ".join(str(face.loop_start) for face in mesh.polygons) + f" {len(corners)}")
    lines.append("corner_vert " + " ".join(map(str, corners)))
    lines.append("corner_edge " + " ".join(str(loop.edge_index) for loop in mesh.loops))
    default = [Vector(normal) for normal in corner_normals(mesh)]
    bpy.data.meshes.remove(mesh)

    by_vert = [unit(0.2) for _ in shape[0]]
    by_face = [unit(0.6) for _ in shape[1]]
    smooth = [by_vert[vert] for vert in corners]
    apart = [by_face[face] for face in face_of]

    def near(size):
        return [(normal + Vector([random.uniform(-size, size) for _ in range(3)])).normalized() for normal in smooth]

    def some(values, others, share):
        return [other if random.random() < share else value for value, other in zip(values, others)]

    zero = [Vector((0, 0, 0))] * len(corners)
    cases = {
        "default": dict(given=default),
        "smooth": dict(given=[normal * 3.0 for normal in smooth]),
        "near_1e-6": dict(given=near(1e-6)),
        "near_1e-4": dict(given=near(1e-4)),
        "near_1e-2": dict(given=near(1e-2)),
        "one_in_five_apart": dict(given=some(smooth, apart, 0.2)),
        "faces_apart": dict(given=apart),
        "some_zero": dict(given=some(smooth, zero, 0.3)),
        "sharp_before": dict(given=near(1e-2), edges=range(1, 99, 4), faces=[2]),
        "zero_over_existing": dict(given=some(zero, apart, 0.15), edges=[3], first=near(1e-2)),
    }
    for case, arguments in cases.items():
        write_case(f"{name}/{case}", shape, **arguments)


for index in range(120):
    size = 10.0 ** random.uniform(-3, 3) if index < 100 else 10.0 ** random.uniform(-19, -16)
    vector = Vector([random.gauss(0, 1) * size for _ in range(3)])
    lines.append(f"n {bits(vector)} {bits(vector.normalized())}")
lines.append(f"n {bits((0, 0, 0))} {bits(Vector((0, 0, 0)).normalized())}")

BUMPS = grid(4, 3)
write_mesh("grid", BUMPS)
write_mesh("folded", folded())
write_mesh("cube", cube())
write_mesh("cut_faces", cut_faces())
write_mesh("degenerate", degenerate())
write_mesh("mirrored", moved(grid(3, 2), (-1.0, 1.0, 1.0)))
write_mesh("scaled", moved(grid(3, 2), (0.013, 0.004, 0.021)))

with open(sys.argv[sys.argv.index("--") + 1], "w", encoding="ascii") as out:
    out.write(f"# Blender {bpy.app.version_string}: Mesh.normals_split_custom_set; see corner_normals_fixture.py\n")
    out.write("\n".join(lines) + "\n")
print("corner normals:", sum(line.startswith("case") for line in lines), "cases,", len(lines), "lines")
