"""Screenshots of section 6 "Pose and animation" of the character panel (WOR-2076). Needs a display.

Run (a private Xvfb, see blender_addon/AGENTS.md):
  blender --factory-startup --enable-event-simulate <a saved empty .blend> --python <this> -- \
      <export root> <scene.json rel> <build record json> <pose clip id> <animation clip id> <shot dir>
Imports the package into the open scene, gives it the build record's `build` (its gender picks the
clip catalogue), opens section 6 and takes: `clips_pose` (the pose clip applied, front view),
`clips_search` (the clip search pop-up open), `clips_play` (the animation clip playing, at the middle
frame, the timeline visible). Also prints `ITEMS <seconds> <count>`, the time of the search list's enum
items callback on the catalogue. Prints `SHOT <path>` per shot and quits.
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
export_root, scene_rel, build_file, pose_id, play_id, shot_dir = argv[:6]
shot_dir = Path(shot_dir)
shot_dir.mkdir(parents=True, exist_ok=True)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")

from starbreaker_addon.character import armour_scene, clips_ops, scene_import, state  # noqa: E402

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene
character = state.get(scene)
character.export_root = export_root
character.package_root = scene_import.import_character(bpy.context, scene, export_root, scene_rel)
character.build_json = json.dumps(json.load(open(build_file))["build"])
armour_scene.apply_outfit(bpy.context, character.package_root, None)


def area_3d():
    window = bpy.context.window_manager.windows[0]
    area = next(a for a in window.screen.areas if a.type == "VIEW_3D")
    return window, area, next(r for r in area.regions if r.type == "WINDOW")


def shot(name: str) -> None:
    window, area, _ = area_3d()
    with bpy.context.temp_override(window=window):
        bpy.ops.wm.redraw_timer(type="DRAW_WIN_SWAP", iterations=1)
    path = shot_dir / f"{name}.png"
    with bpy.context.temp_override(window=window, area=area):
        bpy.ops.screen.screenshot(filepath=str(path))
    print("SHOT", path, flush=True)


def redraw() -> None:
    for area in bpy.context.window_manager.windows[0].screen.areas:
        area.tag_redraw()


def setup():
    window, area, region = area_3d()
    space = area.spaces[0]
    space.show_region_ui = True
    space.shading.type = "SOLID"
    space.overlay.show_floor = False
    with bpy.context.temp_override(window=window, area=area, region=region):
        bpy.ops.view3d.view_axis(type="BACK")  # the package faces +Y
        for obj in bpy.context.view_layer.objects:
            obj.select_set(obj.type == "MESH")
        bpy.ops.view3d.view_selected()
        for obj in bpy.context.view_layer.objects:
            obj.select_set(False)
    # Before the first draw (WOR-1511): only section 6 open.
    character.show_character = False
    character.show_pose = True
    character.pose_clip = pose_id
    return None


def set_category():
    _, area, _ = area_3d()
    sidebar = next(r for r in area.regions if r.type == "UI")
    try:
        sidebar.active_panel_category = "StarBreaker"
    except AttributeError:  # read-only until the sidebar has drawn once
        redraw()
        return 0.5
    redraw()
    return None


def key(kind: str) -> None:
    window = bpy.context.window_manager.windows[0]
    window.event_simulate(kind, "PRESS")
    window.event_simulate(kind, "RELEASE")


def apply(mode: str) -> None:
    window, area, region = area_3d()
    with bpy.context.temp_override(window=window, area=area, region=region):
        print("APPLY", bpy.ops.starbreaker.character_clip_apply(mode=mode), flush=True)
    redraw()


def time_items() -> None:
    clips_ops._items_key = ()  # a cold list
    start = time.perf_counter()
    items = clips_ops._clip_items(None, bpy.context)
    print(f"ITEMS {time.perf_counter() - start:.3f} {len(items)}", flush=True)
    start = time.perf_counter()
    clips_ops._clip_items(None, bpy.context)
    print(f"ITEMS_WARM {time.perf_counter() - start:.4f}", flush=True)


def open_search() -> None:
    window, area, region = area_3d()
    window.event_simulate("MOUSEMOVE", "NOTHING", x=window.width // 2, y=window.height // 2)
    with bpy.context.temp_override(window=window, area=area, region=region):
        bpy.ops.starbreaker.character_clip_pick("INVOKE_DEFAULT")


def play() -> None:
    character.pose_clip = play_id
    apply("PLAY")
    scene.frame_set((scene.frame_start + scene.frame_end) // 2)
    redraw()


STEPS = [
    lambda: key("ESC"), lambda: apply("POSE"), redraw, lambda: shot("clips_pose"),
    time_items, open_search, redraw, lambda: shot("clips_search"), lambda: key("ESC"),
    play, redraw, lambda: shot("clips_play"),
]


def run_steps():
    if not STEPS:
        bpy.ops.wm.quit_blender()
        return None
    STEPS.pop(0)()
    return 2.0


bpy.app.timers.register(setup, first_interval=2.0)
bpy.app.timers.register(set_category, first_interval=3.0)
bpy.app.timers.register(run_steps, first_interval=6.0)
