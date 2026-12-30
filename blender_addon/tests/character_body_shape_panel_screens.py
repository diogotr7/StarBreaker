"""Screenshot of section 3 "Body" with a shaped body (WOR-1673). Needs a display.

Run:
  python3 blender_addon/tests/window_probe.py -- --factory-startup --enable-event-simulate <a saved empty .blend> --python <this> -- <export root> <scene.json rel> <shot dir> [key=value ...]
Imports the package into the open scene, opens section 3, sets the sliders
(default: a shaped body), frames the character and takes a shot. Prints
`SHOT <path>` and quits.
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
SHAPED = {"height": 1.1, "head": 0.92, "shoulders": 1.2, "chest": 1.15, "waist": 0.9, "hips": 1.1, "arms": 1.3, "legs": 1.25}
for pair in argv[3:]:
    k, v = pair.split("=")
    SHAPED[k] = float(v)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")

from starbreaker_addon.character import armour_scene, scene_import, state  # noqa: E402
from starbreaker_addon.character.body_shape_scene import OBJECT_PROP  # noqa: E402

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene
character = state.get(scene)
character.export_root = export_root
character.package_root = scene_import.import_character(bpy.context, scene, export_root, scene_rel)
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
    root = character.package_root
    values = getattr(root, OBJECT_PROP)
    for key, value in SHAPED.items():
        setattr(values, key, value)
    meshes = [o for o in root.children_recursive if o.type == "MESH" and o.visible_get()]
    with bpy.context.temp_override(window=window, area=area, region=region):
        bpy.ops.view3d.view_axis(type="BACK")  # the package faces +Y
        for obj in bpy.context.view_layer.objects:
            obj.select_set(obj in meshes)
        bpy.ops.view3d.view_selected()
        for obj in bpy.context.view_layer.objects:
            obj.select_set(False)
    character.show_character = False
    character.show_body = True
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


STEPS = [lambda: key("ESC"), redraw, lambda: shot("body_panel")]


def run_steps():
    if not STEPS:
        bpy.ops.wm.quit_blender()
        return None
    STEPS.pop(0)()
    return 1.5


bpy.app.timers.register(setup, first_interval=2.0)
bpy.app.timers.register(set_category, first_interval=3.0)
bpy.app.timers.register(run_steps, first_interval=6.0)
