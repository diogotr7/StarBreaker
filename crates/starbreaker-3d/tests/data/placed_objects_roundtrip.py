"""Checks in Blender that a scene with placed objects shows each object of its list.

    STARBREAKER_TEST_P4K=<Data.p4k> STARBREAKER_PLACED_OUT=<dir> cargo test -p starbreaker-3d --lib \
        write_scenes_for_the_check_in_blender -- --ignored
    blender -b --factory-startup --disable-autoexec --python-exit-code 1 \
        --python crates/starbreaker-3d/tests/data/placed_objects_roundtrip.py -- "<dir>" "placed few"

Run it in each supported Blender version, with no add-on. The render must have the model of each object and the
viewport its box, both with the position, rotation and size of the list. `expected.bin` has the list in the axes of the scene.
"""
import json
import sys
import time

import bpy
import numpy as np
from mathutils import Matrix, Quaternion, Vector

#: The order of `ObjectKind::ALL`.
KINDS = ["Rocks", "Trees", "Plants", "Other Objects"]
METRES = 1000.0
folder, name = sys.argv[sys.argv.index("--") + 1:][:2]
problems = []


def same(what, got, want):
    if got != want:
        problems.append(f"{what}: got {got!r}, want {want!r}")


class ReadInstances(bpy.types.RenderEngine):
    """Keeps what a render engine gets."""

    bl_idname = "READ_INSTANCES"
    bl_label = "Read instances"
    read = None

    def render(self, depsgraph):
        ReadInstances.read = instances(depsgraph)


def instances(depsgraph):
    """For each points object: the matrix, the name of the shown object and the size of its mesh, in the order of the points."""
    found = {}
    for instance in depsgraph.object_instances:
        if instance.is_instance:
            shown = instance.object
            found.setdefault(instance.parent.original.name, []).append(
                (np.array(instance.matrix_world), shown.original.name, len(shown.data.vertices), [tuple(corner) for corner in shown.bound_box]))
    return found


def bounds(corners):
    corners = np.array(corners)
    return corners.min(0), corners.max(0)


def check(label, found, expected, models, in_view):
    for kind, plural in enumerate(KINDS):
        rows = expected[expected[:, 0] == kind]
        got = iter(found.pop(f"{name} {plural}", []))
        off = np.zeros(3)
        for row in rows:
            model = models[int(row[1])]
            wanted = Matrix.LocRotScale(Vector(row[2:5] / METRES), Quaternion(row[5:9]), Vector([row[9] / METRES] * 3))
            for part in model:
                source = bpy.data.objects[part]
                item = next(got, None)
                if item is None:
                    problems.append(f"{label} {plural}: too few instances")
                    return
                matrix, shown, vertices, corners = item
                matrix = Matrix(matrix)
                # A box has the 8 corners of the model.
                same(f"{label} {plural} vertices of {part}", vertices, 8 if in_view else len(source.data.vertices))
                if not in_view:
                    same(f"{label} {plural} model", shown, part)
                if max(abs(got - want).max() for got, want in zip(bounds(corners), bounds(source.bound_box))) > 1e-4:
                    problems.append(f"{label} {plural}: the bounds are not those of {part}")
                matrix = matrix @ source.matrix_world.inverted()
                got_place, got_turn, got_size = matrix.decompose()
                place, turn, size = wanted.decompose()
                off = np.maximum(off, [
                    (got_place - place).length * METRES, got_turn.rotation_difference(turn).angle % (2 * np.pi), abs(got_size.x / size.x - 1)])
        same(f"{label} {plural} instances left", len(list(got)), 0)
        print(f"{label} {plural}: {len(rows)} objects, at most {off[0]:.4f} m, {np.degrees(off[1]):.5f} degrees and {off[2]:.2e} of the size off")
        # One step of a 32-bit float at 295 km is 0.03 m, and the angle of a 32-bit rotation is 0.05 degrees off at most.
        if off[0] > 0.06 or off[1] > np.radians(0.06) or off[2] > 1e-4:
            problems.append(f"{label} {plural}: too far off")
    same(f"{label} other instances", sorted(found), [])


start = time.time()
bpy.ops.wm.open_mainfile(filepath=f"{folder}/Packages/{name}/scene.blend")
bpy.context.view_layer.update()
print(f"open: {time.time() - start:.2f} s")
same("libraries that are missing", [library.filepath for library in bpy.data.libraries if library.is_missing], [])
same("add-ons", [key for key in bpy.context.preferences.addons.keys() if "starbreaker" in key.lower()], [])
expected = np.frombuffer(open(f"{folder}/Packages/{name}/expected.bin", "rb").read()).reshape(-1, 10)
models = json.load(open(f"{folder}/models.json"))
scene = bpy.context.scene
same("transparent bounces", scene.cycles.transparent_max_bounces, 32)
group = bpy.data.node_groups["StarBreaker Placed Objects"]
same("nodes that choose", [node.bl_idname for node in group.nodes if "Random" in node.bl_idname or "Distribute" in node.bl_idname], [])
same("links that Blender refuses", [link.to_socket.name for link in group.links if not link.is_valid], [])
for plural in KINDS:
    points = bpy.data.objects[f"{name} {plural}"].data
    same(f"{plural} mesh", points.validate(verbose=True), False)
    same(f"{plural} attributes", {key: points.attributes[key].data_type for key in points.attributes.keys() if key.startswith("starbreaker")},
         {"starbreaker_rotation": "QUATERNION", "starbreaker_size": "FLOAT", "starbreaker_model": "INT",
          **{f"starbreaker_{key}": "FLOAT_VECTOR" for key in ("ground_color", "ground_color_srgb", "bedrock_color", "up_direction", "cover_color")},
          **{f"starbreaker_{key}": "FLOAT" for key in ("ground_gloss", "bedrock_gloss", "cover_smoothness", "cover_slope_limit", "cover_falloff",
                                                       "cover_faces_up", "object_number", "season_offset", "health")}})
same("models in the scene", [obj.name for obj in scene.objects if obj.library], [])

# The camera sees nothing: a render engine gets every instance.
check("view", instances(bpy.context.evaluated_depsgraph_get()), expected, models, True)
bpy.utils.register_class(ReadInstances)
scene.render.engine = "READ_INSTANCES"
scene.render.resolution_x = scene.render.resolution_y = 16
bpy.ops.render.render()
check("render", ReadInstances.read, expected, models, False)

if problems:
    print("\n".join(problems[:20]))
    raise SystemExit(f"FAIL: {len(problems)} problems in {name}")
print(f"PASS {name} in Blender {bpy.app.version_string}: {len(expected)} objects")
