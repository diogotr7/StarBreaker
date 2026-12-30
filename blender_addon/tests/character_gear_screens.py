"""Screenshots of section 5 (Weapons and gear, WOR-1447). Needs a display.

Run:
  python3 blender_addon/tests/window_probe.py -- --factory-startup --enable-event-simulate <a saved empty .blend> --python <this> -- <export root> <scene.json rel> <result json> <shot dir>
Imports the package of a `character build` result into the open scene, puts its
outfit on (`armour_scene`) and its rows in the panel (`armour_ops.outfit_block`),
then takes the shots from timers: section 5 with the gear hotspots, and the
search pop-up of a free port beside a carried item. Prints `SHOT <path>` for each and quits.
"""

import json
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
export_root, scene_rel, result_path, shot_dir = argv[0], argv[1], Path(argv[2]), Path(argv[3])
shot_dir.mkdir(parents=True, exist_ok=True)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import armour, armour_ops, armour_scene, picture, scene_import, state  # noqa: E402

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene
character = state.get(scene)
character.export_root = export_root
root = scene_import.import_character(bpy.context, scene, export_root, scene_rel)
character.package_root = root
result = json.loads(result_path.read_text())
character.build_json = json.dumps(result["build"])
armour_scene.apply_outfit(bpy.context, root, result["outfit"])
anchors = armour_scene.slot_anchors(root, result["outfit"])
character.outfit_json = json.dumps(armour_ops.outfit_block(result, armour.load_catalogue(export_root), anchors))
PORTS = json.loads(character.outfit_json)["ports"]
# A free port beside a carried item (a back port of the backpack), else the first free one.
CARRIED = {p["owner"] for p in PORTS if p["current"]}
FREE = next((p for p in PORTS if not p["current"] and not p["reason"] and p["owner"] in CARRIED),
            next(p for p in PORTS if not p["current"] and not p["reason"]))
picture.render(scene, root)


def area_3d():
    window = bpy.context.window_manager.windows[0]
    area = next(a for a in window.screen.areas if a.type == "VIEW_3D")
    region = next(r for r in area.regions if r.type == "WINDOW")
    return window, area, region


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
    space.overlay.show_axis_x = space.overlay.show_axis_y = False
    space.overlay.show_bones = False
    space.show_object_viewport_empty = False  # the package's helper empties
    with bpy.context.temp_override(window=window, area=area, region=region):
        # The package faces +Y; Blender's "Front" view looks at its back and the rifle on it.
        bpy.ops.view3d.view_axis(type="FRONT")
        for obj in bpy.context.view_layer.objects:
            obj.select_set(obj.type == "MESH")
        bpy.ops.view3d.view_selected()
        for obj in bpy.context.view_layer.objects:
            obj.select_set(False)
    # Set before the first draw (Blender 5.3.1, WOR-1511).
    character.show_character = False
    character.show_armour = False
    character.show_gear = True
    character.show_port_hotspots = True
    return 1.0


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


def key(window, kind: str) -> None:
    window.event_simulate(kind, "PRESS")
    window.event_simulate(kind, "RELEASE")


def close_splash():
    key(bpy.context.window_manager.windows[0], "ESC")


def gear_shot():
    shot("1-gear-section-and-hotspots")


def popup():
    window, area, region = area_3d()
    with bpy.context.temp_override(window=window, area=area, region=region):
        bpy.ops.starbreaker.character_pick("INVOKE_DEFAULT", port=FREE["port"])


def popup_shot():
    shot("2-port-search-popup")


STEPS = [close_splash, gear_shot, popup, popup_shot]


def run_steps():
    if not STEPS:
        bpy.ops.wm.quit_blender()
        return None
    STEPS.pop(0)()
    redraw()
    return 1.5


bpy.app.timers.register(setup, first_interval=0.5)
bpy.app.timers.register(set_category, first_interval=2.0)
bpy.app.timers.register(run_steps, first_interval=4.0)
