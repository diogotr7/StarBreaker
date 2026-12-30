"""Screenshots of section 6 "Pose and animation" of the character panel (WOR-2076, browser WOR-2275). Needs a display.

Run:
  python3 blender_addon/tests/window_probe.py -- --factory-startup --enable-event-simulate <a saved empty .blend> --python <this> -- \
      <export root> <scene.json rel> <build record json> <pose clip id> <long-name clip id> \
      <starbreaker program> <Data.p4k> <shot dir> <prefix> <search text>
Imports the package into the open scene, gives it the build record's `build` (its gender picks the
clip catalogue), opens section 6 and takes `<prefix>_panel` (the pose clip applied at its middle frame,
the browser at its first folder), `<prefix>_folder` (the pose clip's folder open), `<prefix>_long`
(the long-name clip chosen, its full name in the box) and `<prefix>_search` (the browser's search for
`<search text>` from its first folder). Prints `REFRESH <seconds> <rows>` for the largest row write (a search that
finds every clip), `SHOT <path>` per shot, and quits.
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
export_root, scene_rel, build_file, pose_id, long_id, program, p4k, shot_dir, prefix, search_text = argv[:10]
shot_dir = Path(shot_dir)
shot_dir.mkdir(parents=True, exist_ok=True)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")

from starbreaker_addon.character import (  # noqa: E402
    armour_scene, clip_tree, clips_browser, clips_ops, scene_import, state,
)

prefs = bpy.context.preferences.addons["starbreaker_addon"].preferences
prefs.starbreaker_program, prefs.data_p4k = program, p4k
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


def choose(clip_id: str) -> None:
    """Choose a clip and open its folder, as its row's click and the "Folder" button do."""
    character.pose_clip = clip_id
    catalogue = clips_ops.catalogue_of(character)
    view = clips_browser.browser(bpy.context)
    view["search"] = ""
    view.folder = clip_tree.folder_of(catalogue.clip(clip_id))
    clips_browser.refresh(bpy.context, catalogue, clip_id)
    redraw()


def pose_middle() -> None:
    character.pose_frame = clips_ops.catalogue_of(character).clip(pose_id).frames // 2
    apply("POSE")


def time_refresh() -> None:
    catalogue = clips_ops.catalogue_of(character)
    view = clips_browser.browser(bpy.context)
    view.folder = clips_browser.tree_of(catalogue).start()
    view["search"] = "_"  # in every clip name
    start = time.perf_counter()
    clips_browser.refresh(bpy.context, catalogue, character.pose_clip)
    print(f"REFRESH {time.perf_counter() - start:.3f} {len(view.rows)}", flush=True)


def search() -> None:
    view = clips_browser.browser(bpy.context)
    view.folder = clips_browser.tree_of(clips_ops.catalogue_of(character)).start()
    view.search = search_text  # its update writes the rows
    redraw()


STEPS = [
    lambda: key("ESC"), pose_middle, redraw, lambda: shot(f"{prefix}_panel"),
    lambda: choose(pose_id), lambda: shot(f"{prefix}_folder"),
    lambda: choose(long_id), lambda: shot(f"{prefix}_long"),
    time_refresh, search, redraw, lambda: shot(f"{prefix}_search"),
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
