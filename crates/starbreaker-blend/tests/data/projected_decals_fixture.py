"""Blender reference for the geometry of projected decals (WOR-3849), read by
`src/projected_decals/tests.rs`.

It needs the add-on of the git tag `last-material-builder`: the later add-on does not have this
code. Make a worktree of the tag and give its folder as <repo>:

    git worktree add <repo> last-material-builder
    blender -b --factory-startup --python-exit-code 1 --python projected_decals_fixture.py -- <repo> <out file>

The lift of each cut is 0: the exporter lifts the faces by a rule of its own (WOR-4391).

One record on each line. A number is the hex of its little endian bytes: `d` float64, `f` float32.
  frame <position d3> <rotation d4> <half extent d or -> <transform d16 or ->
        <container frame d16, rows> <matrix of the empty f16, rows> <unit axes d9>
  boxes <limit> <frame d16>...          then `layer <chain> <depth> <dropped>` for each box
  touch <frame d16> <low d3> <high d3> <0 or 1>
  object <name> <world matrix f16, rows> <strength f or -> <group number or -> <low d3> <high d3>
         <slots of NoDraw faces> <slots of glass panes>
  mesh / cut ...                        its mesh, then for each projector its cut:
  box <frame d16> <lift d> <slots>      then `cut <slots of the object>` with a mesh, or `none`
A mesh is `offsets <i4...>`, `attribute <domain> <type> <name> <values>` and, for an object,
`groups <count>` with `<number>:<weight f>` for each group of each vertex.
"""
import json
import math
import random
import sys

import bpy
import numpy as np
from mathutils import Euler, Matrix, Quaternion, Vector

repo, path = sys.argv[sys.argv.index("--") + 1:]
sys.path.insert(0, f"{repo}/blender_addon")
from starbreaker_addon.runtime import projected_decal_geometry as G  # noqa: E402
from starbreaker_addon.runtime import projected_decal_utils as U  # noqa: E402
from starbreaker_addon.runtime.constants import PROP_SHADER_FAMILY, PROP_SUBMATERIAL_JSON, PROP_TEMPLATE_KEY, SCENE_AXIS_CONVERSION  # noqa: E402
from starbreaker_addon.runtime.importer.glass_panes import separate_glass_panes  # noqa: E402
from starbreaker_addon.runtime.importer.nodraw_faces import hide_nodraw_faces  # noqa: E402
from starbreaker_addon.runtime.importer.projected_decal_meshes import ReceiverSource  # noqa: E402
from starbreaker_addon.runtime.importer.utils import _scene_matrix_to_blender  # noqa: E402

random.seed(3849)
out = open(path, "w")
#: data type -> (letter, property, width, type to read, type to store)
TYPES = {
    "FLOAT": ("f1", "value", 1, np.float32, "<f4"), "FLOAT2": ("f2", "vector", 2, np.float32, "<f4"),
    "FLOAT_VECTOR": ("f3", "vector", 3, np.float32, "<f4"), "FLOAT_COLOR": ("f4", "color", 4, np.float32, "<f4"),
    "BYTE_COLOR": ("b4", "color_srgb", 4, np.float32, "u1"), "INT16_2D": ("s2", "value", 2, np.int32, "<i2"),
    "INT": ("i1", "value", 1, np.int32, "<i4"), "BOOLEAN": ("t1", "value", 1, bool, "u1"),
    "INT32_2D": ("i2", "value", 2, np.int32, "<i4"),
}


def line(*words):
    print(*words, file=out)


def d(*values):
    return np.asarray(values, "<f8").tobytes().hex()


def f(*values):
    return np.asarray(values, "<f4").tobytes().hex()


def rows(matrix):
    return [float(matrix[r][c]) for r in range(4) for c in range(4)]


def frame(matrix):
    return tuple(tuple(float(matrix[r][c]) for c in range(4)) for r in range(4))


def dump_mesh(mesh):
    offsets = [polygon.loop_start for polygon in mesh.polygons] + [len(mesh.loops)]
    line("offsets", np.asarray(offsets, "<i4").tobytes().hex())
    counts = {"POINT": len(mesh.vertices), "EDGE": len(mesh.edges), "FACE": len(mesh.polygons), "CORNER": len(mesh.loops)}
    for a in mesh.attributes:
        if a.name.startswith((".uv_select", ".select", ".hide", ".pn.", ".vs.", ".es.")):
            continue
        letter, prop, width, read, store = TYPES[a.data_type]
        values = np.empty(width * counts[a.domain], read)
        a.data.foreach_get(prop, values)
        if a.data_type == "BYTE_COLOR":
            values = np.rint(values * 255)
        line("attribute", a.domain[0], letter, a.name, values.astype(store).tobytes().hex())


def random_rotation():
    return Quaternion(Vector([random.gauss(0, 1) for _ in range(4)]).normalized())


def random_projector():
    transform = Matrix.LocRotScale(Vector([random.uniform(-9, 9) for _ in range(3)]), random_rotation(), None)
    q = random_rotation()
    return ([random.uniform(-3, 3) for _ in range(3)], [q.x, q.y, q.z, q.w], random.choice([None, random.uniform(0.1, 2.0)]),
            random.choice([None, [[float(transform[r][c]) for r in range(4)] for c in range(4)]]))


def dump_frames():
    for _ in range(12):
        position, rotation, half, transform = random_projector()
        container = U.mat_mul(U.translation(position), U.rotation_from_xyzw(rotation))
        if half is not None:
            container = U.mat_mul(container, U.uniform_scale(half))
        if transform is not None:
            container = U.mat_mul(U.scene_rows_to_matrix(transform), container)
        local = _scene_matrix_to_blender(U.matrix_to_scene_rows(container)) @ SCENE_AXIS_CONVERSION
        axes = [U.normalized(U.transform_vector(container, axis)) for axis in ((1, 0, 0), (0, 1, 0), (0, 0, 1))]
        line("frame", d(*position), d(*rotation), "-" if half is None else d(half),
             "-" if transform is None else d(*[c for row in transform for c in row]),
             d(*rows(container)), f(*rows(local)), d(*[c for axis in axes for c in axis]))


def random_box(spread, low, high):
    place = Matrix.LocRotScale(Vector([random.uniform(-spread, spread) for _ in range(3)]), random_rotation(),
                               Vector([random.uniform(low, high)] * 3))
    return frame(place)


def dump_boxes():
    for limit, count in ((16, 9), (3, 14)):
        boxes = [random_box(1.6, 0.3, 0.9) for _ in range(count)]
        # Boxes that touch with a whole face.
        boxes += [frame(Matrix.Translation((8.0 + 2.0 * i, 0.0, 0.0))) for i in range(3)]
        line("boxes", limit, *(d(*rows(box)) for box in boxes))
        for layer in G.decal_layers(boxes, limit):
            line("layer", ",".join(map(str, layer.chain)), layer.depth, layer.dropped)
    for _ in range(60):
        box, low = random_box(1.5, 0.2, 1.0), [random.uniform(-2, 1) for _ in range(3)]
        high = [c + random.uniform(0.0, 1.5) for c in low]
        box_low, box_high = U.box_bounds(box)
        near = all(box_low[k] <= high[k] and box_high[k] >= low[k] for k in range(3))
        line("touch", d(*rows(box)), d(*low), d(*high), int(near and U.obb_intersects_aabb(box, low, high)))


def grid(size):
    """Bumpy quads, some cut in triangles, and a face of 19 corners beside them."""
    verts = [(x * 0.4 + random.uniform(-0.05, 0.05), y * 0.4 + random.uniform(-0.05, 0.05), 0.2 * math.sin(1.3 * x + 0.8 * y))
             for y in range(size + 1) for x in range(size + 1)]
    faces = []
    for y in range(size):
        for x in range(size):
            a = y * (size + 1) + x
            quad = (a, a + 1, a + size + 2, a + size + 1)
            faces += [quad[:3], (quad[0], quad[2], quad[3])] if random.random() < 0.4 else [quad]
    base, middle = len(verts), 0.2 * size
    verts += [(middle + 0.7 * math.cos(i * math.tau / 19), middle + 0.7 * math.sin(i * math.tau / 19), 0.31) for i in range(19)]
    faces.append(tuple(range(base, base + 19)))
    # A face with no area has no normal: it stays where it is.
    base = len(verts)
    verts += [(middle, middle, 0.1), (middle + 0.1, middle, 0.1), (middle + 0.2, middle, 0.1)]
    faces.append((base, base + 1, base + 2))
    return verts, faces


def fill(mesh, name, data_type, domain, value):
    attribute = mesh.attributes.new(name, data_type, domain)
    prop = {"FLOAT2": "vector", "FLOAT_VECTOR": "vector", "FLOAT_COLOR": "color", "BYTE_COLOR": "color_srgb"}.get(data_type, "value")
    for item in attribute.data:
        setattr(item, prop, value())


def many(count):
    return lambda: [random.random() for _ in range(count)]


def new_object(name, matrix, strength, with_group, nodraw=(), panes=()):
    mesh = bpy.data.meshes.new(name)
    verts, faces = grid(4)
    mesh.from_pydata(verts, [], faces)
    mesh.shade_smooth()
    mesh.uv_layers.new(name="UVMap")
    mesh.uv_layers.new(name="UVMap.001")
    for layer in mesh.uv_layers:
        for item in layer.data:
            item.uv = random.uniform(-2, 2), random.uniform(-2, 2)
    fill(mesh, "Color", "BYTE_COLOR", "CORNER", many(4))
    fill(mesh, "layer color", "FLOAT_COLOR", "POINT", many(4))
    fill(mesh, "wetness", "FLOAT", "CORNER", random.random)
    fill(mesh, "bend", "FLOAT_VECTOR", "POINT", many(3))
    fill(mesh, "part", "INT", "FACE", lambda: random.randrange(9))
    fill(mesh, "piece", "INT", "CORNER", lambda: random.randrange(9))
    fill(mesh, "flag", "BOOLEAN", "POINT", lambda: random.random() < 0.5)
    fill(mesh, "seam", "BOOLEAN", "EDGE", lambda: random.random() < 0.5)
    for slot in range(3):
        mesh.materials.append(bpy.data.materials.new(f"{name} {slot}"))
    for polygon in mesh.polygons:
        polygon.material_index = random.choice((0, 2, 2, 1))
    mesh.normals_split_custom_set([
        (Vector(mesh.vertices[loop.vertex_index].normal) + Vector([random.uniform(-0.4, 0.4) for _ in range(3)])).normalized()
        for loop in mesh.loops])
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.scene.collection.objects.link(obj)
    obj.matrix_world = matrix
    if with_group:
        obj.vertex_groups.new(name="other").add([0, 3], 0.5, "REPLACE")
        group = obj.vertex_groups.new(name="lift")
        for vert in range(len(verts)):
            if vert % 3:
                group.add([vert], random.choice((0.0, 1.0, random.random())), "REPLACE")
    if strength is not None:
        modifier = obj.modifiers.new("lift", "DISPLACE")
        modifier.strength, modifier.mid_level, modifier.vertex_group = strength, 0.0, "lift"
    for slot in nodraw:
        mesh.materials[slot][PROP_TEMPLATE_KEY] = "nodraw"
    for slot in panes:
        mesh.materials[slot][PROP_SHADER_FAMILY] = "GlassPBR"
        mesh.materials[slot][PROP_SUBMATERIAL_JSON] = json.dumps({"alpha_config": {"cull_back": True}})
    hide_nodraw_faces(obj)
    separate_glass_panes(obj)
    obj["slots"] = json.dumps([nodraw, panes])
    return obj


def dump_object(obj, boxes):
    modifier = obj.modifiers.get("lift")
    nodraw, panes = (",".join(map(str, slots)) or "-" for slots in json.loads(obj["slots"]))
    group = obj.vertex_groups.get("lift")
    depsgraph = bpy.context.evaluated_depsgraph_get()
    low, high = U.world_aabb(frame(obj.matrix_world), [tuple(c) for c in obj.bound_box])
    line("object", obj.name, f(*rows(obj.matrix_world)), "-" if modifier is None else f(modifier.strength),
         "-" if group is None else group.index, d(*low), d(*high), nodraw, panes)
    dump_mesh(obj.data)
    line("groups", len(obj.vertex_groups), *(";".join(f"{g.group}:{f(g.weight)}" for g in v.groups) or "-" for v in obj.data.vertices))
    source = ReceiverSource(obj, depsgraph)
    for box, lift, slots in boxes:
        line("box", d(*rows(box)), d(lift), ",".join(map(str, slots)))
        built = source.cut("cut", box, slots, lift)
        if built is None:
            line("none")
            continue
        mesh, used = built
        line("cut", ",".join(map(str, used)))
        dump_mesh(mesh)
        colors = mesh.color_attributes
        line("names", mesh.uv_layers.active.name, colors.active_color_name.replace(" ", "_") or "-", colors.default_color_name.replace(" ", "_") or "-")


def dump_objects():
    world = Matrix.LocRotScale(Vector((3.1, -2.2, 0.7)), Euler((0.4, -1.1, 2.0)), Vector((1.3, 1.3, 1.3)))
    mirrored = Matrix.LocRotScale(Vector((-0.2, 0.4, 0.1)), Euler((-0.3, 0.2, 0.9)), Vector((-0.7, 1.1, 0.4)))
    objects = [new_object("plain", Matrix.Identity(4), None, False), new_object("lifted", world, 0.006, True),
               new_object("all", mirrored, 0.02, False), new_object("nodraw", world, 0.006, True, nodraw=(1,)),
               new_object("glass", mirrored, None, False, panes=(1,)), new_object("both", world, 0.01, True, nodraw=(0,), panes=(1,))]
    bpy.context.view_layer.update()
    for obj in objects:
        def near(scale, turn=None):
            place = obj.matrix_world @ Vector((random.uniform(0.4, 1.2), random.uniform(0.4, 1.2), random.uniform(-0.1, 0.2)))
            return frame(Matrix.LocRotScale(place, turn or random_rotation(), Vector([scale] * 3)))

        dump_object(obj, [(near(0.45), 0.0, (0, 1, 2)), (near(0.3), 0.0, (2,)), (near(5.0), 0.0, (0, 2)), (near(0.0001), 0.0, (1,)),
                          (frame(Matrix.Translation(obj.matrix_world.translation + Vector((90, 0, 0)))), 0.0, (0, 1, 2)),
                          (frame(obj.matrix_world @ Matrix.LocRotScale(Vector((0.8, 0.8, 0)), None, Vector([0.5] * 3))), 0.0, (0, 1, 2))])


dump_frames()
dump_boxes()
dump_objects()
out.close()
print("projected decals: wrote", path)
