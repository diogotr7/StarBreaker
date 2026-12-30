"""Screenshots of the status-bar progress line during an armour swap (WOR-1912). Needs a display.

Run:
  python3 blender_addon/tests/window_probe.py -- --factory-startup --enable-event-simulate <a saved empty .blend> --python <this> -- <export root> <result json> <starbreaker program> <Data.p4k> <shot dir> <class>...
Imports the package of a `character build` result (sidebar closed), then asks
StarBreaker for the outfit `<class>...` (`armour_ops.request_outfit`, the real
program) and shoots the whole window while the call runs and its result line.
Prints `SHOT <path>` for each and quits.
"""

import copy
import json
import sys
import time
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import blender_user_config  # noqa: E402
import window_probe  # noqa: E402

blender_user_config.require_own()  # it sets the export folder (WOR-2049)
window_probe.require_no_gpu()
argv = sys.argv[sys.argv.index("--") + 1:]
export_root, result_path, program, p4k, shot_dir = argv[0], Path(argv[1]), argv[2], argv[3], Path(argv[4])
wear = argv[5:]
shot_dir.mkdir(parents=True, exist_ok=True)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import (  # noqa: E402
    armour, armour_ops, armour_scene, operators, outfit_calls, progress, scene_import, state,
)

prefs = bpy.context.preferences.addons["starbreaker_addon"].preferences
prefs.starbreaker_program, prefs.data_p4k = program, p4k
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


def shot(name: str) -> None:
    window = bpy.context.window_manager.windows[0]
    with bpy.context.temp_override(window=window):
        bpy.ops.wm.redraw_timer(type="DRAW_WIN_SWAP", iterations=1)
        bpy.ops.screen.screenshot(filepath=str(shot_dir / f"{name}.png"))
    print("SHOT", shot_dir / f"{name}.png", flush=True)


def key(kind: str) -> None:
    window = bpy.context.window_manager.windows[0]
    window.event_simulate(kind, "PRESS")
    window.event_simulate(kind, "RELEASE")


started = []


def step():
    if not started:
        key("ESC")  # the first-run splash
        # The outfit is `wear`: each slot empty, then the pieces on their slots.
        catalogue = armour.load_catalogue(export_root)
        empty = copy.deepcopy(armour_ops.view_block(bpy.context.scene))
        for row in empty.get("slots") or []:
            row["current"] = None
        pieces = [catalogue.piece(key) for key in wear]
        message = armour_ops.request_outfit(bpy.context, outfit_calls.set_after(empty, [(p.key, p.name, p.type) for p in pieces]))
        print("START", repr(message), flush=True)
        started.append(time.monotonic())
        return 2.0
    elapsed = time.monotonic() - started[0]
    if operators.job_running():
        shot(f"running_{elapsed:03.0f}s")
        return 4.0
    if len(started) == 1:
        started.append(elapsed)
        return 0.3
    shot("done")
    print("RESULT", [(line.level, line.text) for line in progress.lines()], flush=True)
    bpy.ops.wm.quit_blender()
    return None


bpy.app.timers.register(step, first_interval=1.0)
