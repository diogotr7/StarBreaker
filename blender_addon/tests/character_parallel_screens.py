"""Three slot changes in quick succession while calls run (WOR-1918). Needs a display.

Run:
  python3 blender_addon/tests/window_probe.py -- --factory-startup --enable-event-simulate <a saved empty .blend> --python <this> -- <export root> <result json> <starbreaker program> <Data.p4k> <shot dir> <class>...
Imports the package of a `character build` result, then picks each `<class>`
on its slot (`slot_map._apply`, as the slot button does; the real program),
0.5 s apart, so the calls run at the same time. Shoots the window while they
run (the status bar lists each call) and at the end. Prints `LINES` (the
progress lines at each shot), `WORN` (the classes on the slots at the end),
`MISSING` (the asked classes not worn), `MAXGAP` (the longest time, in seconds,
between two runs of a 0.1 s timer: how long Blender was not usable) and quits.
"""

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
picks = argv[5:]
shot_dir.mkdir(parents=True, exist_ok=True)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import (  # noqa: E402
    armour, armour_ops, armour_scene, operators, outfit, progress, scene_import, slot_map, state,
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
catalogue = armour.load_catalogue(export_root)
character.outfit_json = json.dumps(armour_ops.outfit_block(result, catalogue, anchors))


def slot_of(key: str) -> str:
    kind = catalogue.piece(key).type.lower()
    rows = armour_ops.view_block(scene).get(outfit.SLOTS) or []
    return next(r["port"] for r in rows if kind in (t.lower() for t in r.get("types") or []))


def shot(name: str) -> None:
    window = bpy.context.window_manager.windows[0]
    with bpy.context.temp_override(window=window):
        bpy.ops.wm.redraw_timer(type="DRAW_WIN_SWAP", iterations=1)
        bpy.ops.screen.screenshot(filepath=str(shot_dir / f"{name}.png"))
    print("SHOT", shot_dir / f"{name}.png", flush=True)
    print("LINES", name, progress.overlay_texts(), flush=True)


beats: list[float] = []


def heartbeat():
    beats.append(time.monotonic())
    return 0.1


started: list[float] = []


def step():
    if len(started) < len(picks):
        if not started:
            window = bpy.context.window_manager.windows[0]
            window.event_simulate("ESC", "PRESS")  # the first-run splash
            window.event_simulate("ESC", "RELEASE")
        key = picks[len(started)]
        message = slot_map._apply(bpy.context, slot_of(key), key)
        print("PICK", key, repr(message), "pending", sorted(armour_ops.pending_ports(scene)), flush=True)
        started.append(time.monotonic())
        return 0.5
    elapsed = time.monotonic() - started[0]
    if operators.job_running():
        shot(f"running_{elapsed:03.0f}s")
        return 3.0
    shot("done")
    worn = sorted(r["current"]["class"] for r in armour_ops.block(character).get(outfit.SLOTS) or [] if r.get("current"))
    print("WORN", worn, flush=True)
    print("MISSING", sorted(set(k.lower() for k in picks) - set(w.lower() for w in worn)), flush=True)
    print("ELAPSED", round(elapsed, 1), flush=True)
    gaps = [b - a for a, b in zip(beats, beats[1:])]
    print("MAXGAP", round(max(gaps), 2) if gaps else None, flush=True)
    bpy.ops.wm.quit_blender()
    return None


bpy.app.timers.register(heartbeat, first_interval=0.1)
bpy.app.timers.register(step, first_interval=1.0)
