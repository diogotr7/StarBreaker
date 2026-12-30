"""Screenshots of the face shape: section 2 "Shape" and the face hotspots (WOR-1672). Needs a display.

Run:
  python3 blender_addon/tests/window_probe.py -- --factory-startup --enable-event-simulate <a saved empty .blend> --python <this> -- <export root> <scene.json rel> <shot dir>
Imports the package into the open scene, opens section 2 (its "Shape" fold-out
open), turns the face hotspots on, frames the head and takes a shot; then
"Random" and a second shot. Prints `SHOT <path>` and quits.
"""

import sys
from pathlib import Path

import bpy

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import blender_user_config  # noqa: E402
import window_probe  # noqa: E402

blender_user_config.require_own()  # it sets the export folder (WOR-2049)
window_probe.require_no_gpu()
argv = sys.argv[sys.argv.index("--") + 1:]
export_root, scene_rel, shot_dir = argv[0], argv[1], Path(argv[2])
shot_dir.mkdir(parents=True, exist_ok=True)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")

from starbreaker_addon.character import face_shape_scene, scene_import, state  # noqa: E402

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene
character = state.get(scene)
character.export_root = export_root
character.package_root = scene_import.import_character(bpy.context, scene, export_root, scene_rel)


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
    root = character.package_root
    shape = face_shape_scene.face_shape(root)
    head = face_shape_scene.mesh_objects(root, shape.meshes[0])[0]
    with bpy.context.temp_override(window=window, area=area, region=region):
        bpy.ops.view3d.view_axis(type="BACK")  # the package faces +Y
        for obj in bpy.context.view_layer.objects:
            obj.select_set(obj == head)
        bpy.ops.view3d.view_selected()
        for obj in bpy.context.view_layer.objects:
            obj.select_set(False)
    character.show_character = False
    character.show_face = True
    character.show_face_hotspots = True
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


def random_face() -> None:
    bpy.ops.starbreaker.face_shape_random()
    redraw()


STEPS = [lambda: key("ESC"), redraw, lambda: shot("face_shape_file"), random_face, redraw, lambda: shot("face_shape_random")]


def run_steps():
    if not STEPS:
        bpy.ops.wm.quit_blender()
        return None
    STEPS.pop(0)()
    return 1.5


bpy.app.timers.register(setup, first_interval=2.0)
bpy.app.timers.register(set_category, first_interval=3.0)
bpy.app.timers.register(run_steps, first_interval=6.0)
