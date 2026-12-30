"""Blender reference for the raised sheets (WOR-3850), read by the tests of `src/raised_sheets.rs`.
It needs the add-on of the git tag `last-material-builder`: the later add-on does not have this
code. Make a worktree of the tag and give its folder as <repo>:

    git worktree add <repo> last-material-builder
    blender -b --factory-startup --python-exit-code 1 --python raised_sheets_fixture.py -- <repo> <out file>

One line for each mesh. A float is the hex of its little endian bytes. The words:
  <opaque slots> <sheets, or -> <largest scale f8> <positions f4> <face offsets> <corner vertices> <slot of each face>
"""
import random
import sys

import bpy
import numpy as np
from mathutils import Euler, Matrix, Vector

repo, path = sys.argv[sys.argv.index("--") + 1:]
sys.path.insert(0, f"{repo}/blender_addon")
from starbreaker_addon.runtime.importer.raised_sheets import _mesh_sheets  # noqa: E402

random.seed(3850)


def numbers(values):
    return ",".join(map(str, values)) or "-"


def grid(place, size, count, holes=0.0, bend=0.0):
    """Quads and triangles in a square on ``place``; ``holes``: the share of the cells with no face."""
    points = [place @ Vector((size * x / count, size * y / count, bend * (x / count - 0.5) ** 2))
              for y in range(count + 1) for x in range(count + 1)]
    faces = []
    for y in range(count):
        for x in range(count):
            a = y * (count + 1) + x
            quad = (a, a + 1, a + count + 2, a + count + 1)
            if random.random() < holes:
                continue
            faces += [quad] if random.random() < 0.6 else [quad[:3], (quad[0], *quad[2:])]
    return points, faces


def case(number):
    turn = Matrix.LocRotScale(Vector([random.uniform(-3, 3) for _ in range(3)]), Euler([random.uniform(-3, 3) for _ in range(3)]), None)
    size = random.choice((0.12, 0.5, 2.0))
    points, faces, slots = [], [], []

    def add(slot, part):
        first = len(points)
        points.extend(turn @ point for point in part[0])
        faces.extend(tuple(first + corner for corner in face) for face in part[1])
        slots.extend([slot] * len(part[1]))

    # A panel with holes, so that a part of a sheet is over nothing: near the limit of 90 %.
    add(0, grid(Matrix.Identity(4), size, random.choice((1, 6, 9)), random.choice((0.0, 0.05, 0.1, 0.2)), random.choice((0.0, 0.01))))
    heights = (0.0, 0.0002, 0.0005, 0.0009, 0.004, 0.006, 0.0119, 0.012, 0.0125, 0.05, -0.004)
    for slot in range(1, random.choice((2, 3, 4))):
        place = Matrix.Translation(Vector((random.uniform(0, 0.4) * size, random.uniform(0, 0.4) * size, random.choice(heights))))
        if random.random() < 0.3:
            place @= Matrix.Rotation(random.choice((0.004, 0.02, 3.14159)), 4, "X")
        add(slot, grid(place, size * random.choice((0.2, 0.5, 0.7)), random.choice((1, 4, 10)), random.choice((0.0, 0.1))))
    if number % 20 == 0:  # more triangles than a sheet has
        add(len(set(slots)), grid(Matrix.Translation(Vector((0, 0, 0.005))), size * 0.8, 21))
    mesh = bpy.data.meshes.new(f"case{number}")
    mesh.from_pydata(points, [], faces)
    mesh.polygons.foreach_set("material_index", slots)
    for _ in range(max(slots) + 1):
        mesh.materials.append(None)
    obj = bpy.data.objects.new(mesh.name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    if number % 3 == 0:
        scale = random.choice((0.4, 1.7, -1.2))
        obj.matrix_world = Matrix.LocRotScale(Vector((4, 5, 6)), Euler((1, 2, 3)), Vector((scale, scale, scale * random.choice((1.0, 0.8)))))
    bpy.context.view_layer.update()
    opaque = [slot for slot in range(max(slots) + 1) if slot == 0 or random.random() < 0.9]
    return obj, opaque


found = 0
with open(path, "w") as out:
    for number in range(160):
        obj, opaque = case(number)
        mesh = obj.data
        sheets = sorted(int(slot) for slot in _mesh_sheets(obj, frozenset(opaque)))
        found += len(sheets)
        points, starts, corners, slots = (np.empty(3 * len(mesh.vertices), "<f4"), np.empty(len(mesh.polygons), np.int32),
                                          np.empty(len(mesh.loops), np.int32), np.empty(len(mesh.polygons), np.int32))
        mesh.vertices.foreach_get("co", points)
        mesh.polygons.foreach_get("loop_start", starts)
        mesh.loops.foreach_get("vertex_index", corners)
        mesh.polygons.foreach_get("material_index", slots)
        scale = np.array([max(abs(s) for s in obj.matrix_world.to_scale())], "<f8")
        print(numbers(opaque), numbers(sheets), scale.tobytes().hex(), points.tobytes().hex(), numbers([*starts, len(corners)]),
              numbers(corners), numbers(slots), file=out)
print(f"raised sheets: {found} sheets in 160 meshes, wrote", path)
