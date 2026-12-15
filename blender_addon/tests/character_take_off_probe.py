"""Blender probe of a take-off (WOR-1917) on a real `character build` package. Game data: never in the repository.

Run: blender -b --factory-startup --python-exit-code 1 --python <this> -- \
    <export root> <result json> <port> <mode> <out json> [<shot png>]

Imports the package of the result (as the panel does), then:
- `clear`: clicks X on the row `<port>` (`starbreaker.character_clear`) with
  the StarBreaker call stubbed, and records the calls it starts and the time;
- `busy:<row>`: the same click while an outfit call runs that empties `<row>`
  and still carries the item (WOR-1918): the clear must go to a new call, not
  into the scene at once;
- `rebuild:<result json>`: applies that result (`armour_ops.apply_outfit`),
  the program's answer for the same take-off.
Writes `<out json>`: the calls, the time, the outfit block and rows, and the
scene (each object under the package root with its parent, visibility,
modifiers and world matrix), so the two modes can be compared. With
`<shot png>`, a Workbench render after the change.
"""

import json
import sys
import time
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import blender_user_config  # noqa: E402

blender_user_config.require_own()  # it sets the export folder (WOR-2049)
argv = sys.argv[sys.argv.index("--") + 1:]
export_root, result_path, port, mode, out_path = argv[0], Path(argv[1]), argv[2], argv[3], Path(argv[4])
shot = Path(argv[5]) if len(argv) > 5 else None

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import (  # noqa: E402
    armour, armour_ops, armour_scene, operators, outfit_calls, picture, scene_import, state,
)
from starbreaker_addon.character.cli_result import BuildResult  # noqa: E402

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene
character = state.get(scene)
character.export_root = export_root
result = json.loads(result_path.read_text())
root = scene_import.import_character(bpy.context, scene, export_root, result["scene"])
character.package_root = root
character.build_json = json.dumps(result["build"])
armour_scene.apply_outfit(bpy.context, root, result["outfit"])
anchors = armour_scene.slot_anchors(root, result["outfit"])
character.outfit_json = json.dumps(armour_ops.outfit_block(result, armour.load_catalogue(export_root), anchors))
picture.render_later = lambda scene_name: None  # the picture needs a window

calls = []
cancelled = []
operators.start_build = lambda *args, **kwargs: calls.append(kwargs.get("wear")) or ""
operators.cancel_build = cancelled.append
if mode.startswith("busy:"):  # a call that empties the row busy:<row> (and carries the item) still runs
    other = outfit_calls.slot_after(armour_ops.block(character), mode[len("busy:"):], None)
    running = outfit_calls.SceneCalls(serial=1, desired=other)
    running.calls[1] = outfit_calls.Call(1, other)
    armour_ops._scenes[scene.name] = running
start = time.perf_counter()
if mode == "clear" or mode.startswith("busy:"):
    done = bpy.ops.starbreaker.character_clear(port=port)
elif mode.startswith("rebuild:"):
    rebuild = json.loads(Path(mode[len("rebuild:"):]).read_text())
    done = armour_ops.apply_outfit(scene.name, BuildResult(ok=True, message="", data=rebuild))
else:
    raise SystemExit(f"unknown mode {mode}")
seconds = time.perf_counter() - start


def matrix(obj):
    return [round(v, 4) for row in obj.matrix_world for v in row]


bpy.context.view_layer.update()
objects = {
    obj.name: {
        "parent": obj.parent.name if obj.parent else None,
        "parent_type": obj.parent_type,
        "parent_bone": obj.parent_bone,
        "hidden": obj.hide_get(),
        "hide_render": obj.hide_render,
        "modifiers": [m.name for m in obj.modifiers],
        "matrix": matrix(obj),
    }
    for obj in root.children_recursive
}
block = json.loads(character.outfit_json)
out_path.write_text(json.dumps({
    "done": str(done), "calls": calls, "cancelled": cancelled, "seconds": seconds,
    "outfit": json.loads(root.get(armour_scene.PROP_OUTFIT) or "{}"),
    "block": block, "objects": objects,
}, indent=1, sort_keys=True))

if shot is not None:
    for obj in list(bpy.data.objects):
        if obj.type in {"CAMERA", "LIGHT"}:
            bpy.data.objects.remove(obj)
    camera = bpy.data.objects.new("probe_camera", bpy.data.cameras.new("probe_camera"))
    scene.collection.objects.link(camera)
    camera.location = (0.0, -3.2, 1.1)  # in front of the character, which faces -Y
    camera.rotation_euler = (1.5708, 0.0, 0.0)
    scene.camera = camera
    scene.render.engine = "BLENDER_WORKBENCH"
    scene.render.resolution_x, scene.render.resolution_y = 600, 900
    scene.render.filepath = str(shot)
    bpy.ops.render.render(write_still=True)
print(f"PROBE {mode} calls={len(calls)} seconds={seconds:.3f}")
