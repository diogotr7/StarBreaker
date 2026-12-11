"""Screenshots of the character builder layout prototype (WOR-1511). Needs a display.

Run (a private Xvfb, see blender_addon/AGENTS.md):
  blender --factory-startup --enable-event-simulate <a saved empty .blend> --python <this> -- <export root> <scene.json rel> <outfit json> <shot dir>
Imports the package into the open scene, sets the outfit block, draws the
picture, then takes the shots from timers: the slot map (sections 4, 5), the
hotspots on the model (armour, then gear), a hover tooltip and a search pop-up.
Prints `SHOT <path>` for each and quits.
"""

import sys
from pathlib import Path

import bpy
from bpy_extras import view3d_utils

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))
argv = sys.argv[sys.argv.index("--") + 1:]
export_root, scene_rel, outfit_path, shot_dir = argv[0], argv[1], Path(argv[2]), Path(argv[3])
shot_dir.mkdir(parents=True, exist_ok=True)

bpy.ops.preferences.addon_enable(module="starbreaker_addon")
from starbreaker_addon.character import picture, scene_import, state  # noqa: E402

for obj in list(bpy.data.objects):
    bpy.data.objects.remove(obj)
scene = bpy.context.scene
character = state.get(scene)
character.export_root = export_root
root = scene_import.import_character(bpy.context, scene, export_root, scene_rel)
character.package_root = root
character.build_json = '{"version": 1, "gender": "Female", "source": {"kind": "default"}}'
character.outfit_json = outfit_path.read_text()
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


def gizmo_point(bone_name: str) -> tuple[int, int]:
    window, area, region = area_3d()
    armature = picture.armature_of(root)
    location = armature.matrix_world @ armature.pose.bones[bone_name].head
    x, y = view3d_utils.location_3d_to_region_2d(region, area.spaces[0].region_3d, location)
    return int(region.x + x), int(region.y + y)


def setup():
    window, area, region = area_3d()
    space = area.spaces[0]
    space.show_region_ui = True
    space.shading.type = "SOLID"
    space.overlay.show_floor = False
    space.overlay.show_axis_x = space.overlay.show_axis_y = False
    space.overlay.show_bones = False
    with bpy.context.temp_override(window=window, area=area, region=region):
        # The package's forward axis is +Y: Blender's "Back" view looks at it from the front.
        bpy.ops.view3d.view_axis(type="BACK")
        for obj in bpy.context.view_layer.objects:
            obj.select_set(obj.type == "MESH")
        bpy.ops.view3d.view_selected()
        for obj in bpy.context.view_layer.objects:
            obj.select_set(False)
    # Set before the first draw: after it, a layout panel's open state set from
    # Python goes back to the drawn state (Blender 5.3.1, WOR-1511).
    character.show_character = False
    character.show_armour = True
    character.show_gear = True
    return 1.0


def set_category():
    _, area, _ = area_3d()
    sidebar = next(r for r in area.regions if r.type == "UI")
    try:
        sidebar.active_panel_category = "StarBreaker"
    except AttributeError:  # read-only until the sidebar has drawn once
        redraw()
        return 0.5
    print("SIDEBAR UNITS", sidebar.width / (20 * bpy.context.preferences.system.ui_scale), flush=True)
    redraw()
    return None


def key(window, kind: str) -> None:
    window.event_simulate(kind, "PRESS")
    window.event_simulate(kind, "RELEASE")


STEPS = []


def step(fn):
    STEPS.append(fn)
    return fn


@step
def close_splash():
    key(bpy.context.window_manager.windows[0], "ESC")


@step
def armour_map():
    shot("1-armour-slot-map")


@step
def armour_hotspots():
    character.show_slot_hotspots = True
    redraw()


@step
def armour_hotspots_shot():
    shot("2-armour-hotspots")


@step
def gear_hotspots():
    character.show_slot_hotspots = False
    character.show_port_hotspots = True
    redraw()


@step
def gear_shot():
    shot("3-gear-ports-and-hotspots")


@step
def hover():
    window = bpy.context.window_manager.windows[0]
    x, y = gizmo_point("LeftPec_def")
    window.event_simulate("MOUSEMOVE", "NOTHING", x=x - 3, y=y)
    window.event_simulate("MOUSEMOVE", "NOTHING", x=x, y=y)


@step
def hover_shot():
    shot("4-hotspot-hover")


@step
def outfit_map():
    window, area, region = area_3d()
    character.show_port_hotspots = False
    window.event_simulate("MOUSEMOVE", "NOTHING", x=area.x + area.width // 2, y=area.y + area.height // 2)
    with bpy.context.temp_override(window=window, area=area, region=region):
        bpy.ops.wm.call_panel(name="STARBREAKER_PT_character_outfit_map", keep_open=True)


@step
def outfit_map_shot():
    shot("5-outfit-map-popup")


@step
def close_map():
    key(bpy.context.window_manager.windows[0], "ESC")


@step
def popup():
    window, area, region = area_3d()
    character.show_port_hotspots = False
    with bpy.context.temp_override(window=window, area=area, region=region):
        bpy.ops.starbreaker.character_pick("INVOKE_DEFAULT", port="Armor_Helmet")


@step
def popup_shot():
    shot("6-search-popup")


def run_steps():
    if not STEPS:
        bpy.ops.wm.quit_blender()
        return None
    STEPS.pop(0)()
    return 1.5


bpy.app.timers.register(setup, first_interval=2.0)
bpy.app.timers.register(set_category, first_interval=3.0)
bpy.app.timers.register(run_steps, first_interval=6.0)
