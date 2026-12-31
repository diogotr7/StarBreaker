"""Checks in Blender that a scene with placed objects shows each object of its list.

    STARBREAKER_TEST_P4K=<Data.p4k> STARBREAKER_PLACED_OUT=<dir> cargo test -p starbreaker-3d --lib \
        write_scenes_for_the_check_in_blender -- --ignored
    blender -b --factory-startup --disable-autoexec --python-exit-code 1 \
        --python crates/starbreaker-3d/tests/data/placed_objects_roundtrip.py -- "<dir>" "placed few"

Run it in each supported Blender version, with no add-on. The render must have the model of each object and the
viewport its box, both with the position, rotation and size of the list. `expected.bin` has the list in the axes of the scene.

Then the level of each object must be the one that the rule of the game gives (WOR-4923, `levels.json`), for a camera near and far, with
another lens and at two frames of an animation. The rule is written here a second time, without the nodes.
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


def quaternion_matrices(quaternions):
    """Rotation matrices of quaternions w, x, y, z."""
    w, x, y, z = quaternions.T
    return np.array([[1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)],
                     [2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)],
                     [2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)]]).transpose(2, 0, 1)


def wanted_models(expected, levels, camera, body_turn, zoom):
    """The model that each object shows, and how near its distance is to a change, as a share. `camera` is in metres."""
    shown, margin = expected[:, 1].astype(int).copy(), np.full(len(expected), np.inf)
    to_body = np.array(Quaternion(body_turn).to_matrix()).T
    for number, level in enumerate(levels):
        rows = np.flatnonzero(expected[:, 1] == number)
        if not level["from"] or not len(rows):
            continue
        size = expected[rows, 9]
        # From the axes of the model to those of the body, in which the box is.
        turns = np.einsum("ij,njk->nik", to_body, quaternion_matrices(expected[rows, 5:9]))
        center = (expected[rows, 2:5] - camera) @ to_body.T + turns @ np.array(level["center"]) * size[:, None]
        half = np.abs(turns) @ np.array(level["half"]) * size[:, None]
        distance = np.linalg.norm(np.maximum(np.abs(center) - half, 0), axis=1) - level["radius"] * size
        starts = np.array(level["from"])[None] * size[:, None] * zoom
        count = (starts <= distance[:, None]).sum(1)
        shown[rows] = np.where(count > 0, level["first"] + count - 1, number)
        margin[rows] = np.abs(distance[:, None] / starts - 1).min(1)
    return shown, margin


def check(label, found, expected, models, in_view, shown):
    for kind, plural in enumerate(KINDS):
        rows = expected[expected[:, 0] == kind]
        got = iter(found.pop(f"{name} {plural}", []))
        off = np.zeros(3)
        for row, number in zip(rows, shown[expected[:, 0] == kind]):
            model = models[number]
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
bpy.utils.register_class(ReadInstances)
scene.render.engine = "READ_INSTANCES"
scene.render.resolution_x, scene.render.resolution_y = 32, 18
levels = json.load(open(f"{folder}/levels.json"))
full = expected[:, 1].astype(int)
points = [bpy.data.objects[f"{name} {plural}"] for plural in KINDS]
body_turn = points[0].matrix_world.to_quaternion()
camera = scene.camera
camera.rotation_mode = "QUATERNION"
switch = next(item.identifier for item in group.interface.items_tree if item.name == "Simpler Models Far Away")
same("switch", [thing.modifiers[0][switch] for thing in points], [True] * len(points))


def render(label, wanted):
    bpy.ops.render.render()
    check(label, ReadInstances.read, expected, models, False, wanted)


def set_switch(is_on):
    for thing in points:
        thing.modifiers[0][switch] = is_on
        thing.update_tag()
    bpy.context.view_layer.update()


def rule(label):
    """What the rule wants for the camera as it is now."""
    scene.view_layers[0].update()
    at = np.array(camera.matrix_world.translation, dtype=float) * METRES
    side = max(scene.render.resolution_x, scene.render.resolution_y) / scene.render.resolution_y
    shown, margin = wanted_models(expected, levels, at, body_turn, 2 * camera.data.lens / camera.data.sensor_width * side)
    # The place of the camera has 32 bits, so an object right at a change can be on either side of it.
    close = margin < 1e-3
    print(f"{label}: {np.bincount(np.where(shown == full, 0, 1), minlength=2)[1]} of {len(shown)} objects have a simpler model, {close.sum()} are at a change")
    return shown, close


def check_rule(label):
    shown, close = rule(label)
    bpy.ops.render.render()
    # Which model an object at a change has: that of the render, if it is one of the model's own.
    if close.any():
        for kind, plural in enumerate(KINDS):
            rows = np.flatnonzero(expected[:, 0] == kind)
            got = [item[1] for item in ReadInstances.read[f"{name} {plural}"]]
            at = 0
            for row in rows:
                if close[row]:
                    level = levels[full[row]]
                    own = [full[row], *range(level["first"], level["first"] + len(level["from"]))]
                    shown[row] = next((number for number in own if got[at] == models[number][0]), shown[row])
                at += len(models[shown[row]])
    check(label, ReadInstances.read, expected, models, False, shown)
    return shown


set_switch(False)
check("view, off", instances(bpy.context.evaluated_depsgraph_get()), expected, models, True, full)
render("render, off", full)
set_switch(True)
middle = np.median(expected[:, 2:5], axis=0) / METRES
up = middle / np.linalg.norm(middle)
places = {"near": middle + up * 0.02, "far": middle + up * 0.3, "very far": middle + up * 5.0}
seen = {}
for label, place in places.items():
    camera.location = place
    seen[label] = check_rule(label)
same("the camera changes the models", len({tuple(shown) for shown in seen.values()}), 3)
same("levels that no camera shows", sorted({number for level in levels for number in range(level["first"], level["first"] + len(level["from"]))}
                                          - {int(number) for shown in seen.values() for number in shown}), [])
camera.location = places["far"]
camera.data.lens *= 4
same("the lens changes the models", (check_rule("far, long lens") == seen["far"]).all(), False)
scene.render.resolution_x, scene.render.resolution_y = 18, 32
check_rule("far, long lens, upright picture")
scene.render.resolution_x, scene.render.resolution_y = 32, 18
camera.data.lens /= 4
for frame, place in ((1, places["near"]), (11, places["very far"])):
    camera.location = place
    camera.keyframe_insert("location", frame=frame)
for frame in (1, 6, 11):
    scene.frame_set(frame)
    check_rule(f"frame {frame}")
camera.animation_data_clear()
camera.location = places["very far"]
camera.data.type = "ORTHO"
render("no perspective", full)
camera.data.type = "PERSP"
scene.camera = None
bpy.context.view_layer.update()
check("no camera", instances(bpy.context.evaluated_depsgraph_get()), expected, models, True, full)

if problems:
    print("\n".join(problems[:20]))
    raise SystemExit(f"FAIL: {len(problems)} problems in {name}")
print(f"PASS {name} in Blender {bpy.app.version_string}: {len(expected)} objects")
