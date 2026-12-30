"""Press Export System Skies from a cold start, choose a system, render the star lamp (WOR-2494).

Run it with the window launcher on a package ``scene.blend`` whose
export root has no ``Data/skyboxes.json``:

    SB_ADDON_DIR=<repo>/blender_addon SB_PROGRAM=<starbreaker> SB_P4K=<Data.p4k> \\
    SB_SYSTEM=stanton SB_PROBE_OUT=<dir> \\
        python3 blender_addon/tests/window_probe.py --timeout 900 -- \\
        --factory-startup --enable-event-simulate <package>/scene.blend --python <this file>

The probe enables the add-on, loads the materials, checks that the export root has
no index, then invokes ``starbreaker.export_system_skies`` as the button does. A
20 ms timer records every progress text the bar shows and the longest gap between
ticks (the longest UI freeze). When the export ends it chooses ``SB_SYSTEM``, turns
the Star Lamp on and renders, then turns it off and renders again (64 samples,
denoise on; on the CPU, because the launcher hides the GPU). ``<dir>/result.json`` holds the record;
``<dir>/lamp_on.png`` and ``<dir>/lamp_off.png`` are the renders. The star
direction is the user's setting, so the probe sets ``SB_DIRECTION`` (default
``-0.5,0.6,-0.6``) to light the ship from the side.
"""

import json
import math
import os
from pathlib import Path
import sys
import time

import bpy
from mathutils import Vector

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "tests"))
import window_probe  # noqa: E402

window_probe.require_no_gpu()
sys.path.insert(0, os.environ["SB_ADDON_DIR"])
bpy.ops.preferences.addon_enable(module="starbreaker_addon")

from starbreaker_addon import ui  # noqa: E402
from starbreaker_addon.runtime.constants import (  # noqa: E402
    PROP_PACKAGE_ROOT,
    SCENE_STAR_COLOR_PROP,
    SCENE_STAR_DIRECTION_PROP,
    SCENE_STAR_LAMP_PROP,
    SCENE_STAR_STRENGTH_PROP,
    SCENE_SYSTEM_SKY_PROP,
)
from starbreaker_addon.runtime.package_passes import complete_package  # noqa: E402
from starbreaker_addon.runtime.render_rule import apply_render_rule  # noqa: E402
from starbreaker_addon.runtime.system_sky import STAR_LAMP_NAME, system_skies  # noqa: E402

OUT = Path(os.environ["SB_PROBE_OUT"])
SYSTEM = os.environ.get("SB_SYSTEM", "stanton")
DIRECTION = tuple(float(v) for v in os.environ.get("SB_DIRECTION", "-0.5,0.6,-0.6").split(","))
TIMEOUT_SECONDS = float(os.environ.get("SB_PROBE_TIMEOUT", "600"))
OUT.mkdir(parents=True, exist_ok=True)

prefs = bpy.context.preferences.addons["starbreaker_addon"].preferences
prefs.starbreaker_program = os.environ["SB_PROGRAM"]
prefs.data_p4k = os.environ.get("SB_P4K", "")

root = next(obj for obj in bpy.data.objects if obj.get(PROP_PACKAGE_ROOT))
for obj in bpy.context.view_layer.objects:
    obj.select_set(False)
root.select_set(True)
bpy.context.view_layer.objects.active = root
complete_package(bpy.context, root)
package = ui._selected_package(bpy.context)
state = {"cold_start_index": system_skies(package.export_root) is not None, "texts": [], "ticks": []}


def _window_override():
    window = bpy.context.window_manager.windows[0]
    area = next(area for area in window.screen.areas if area.type == "VIEW_3D")
    region = next(region for region in area.regions if region.type == "WINDOW")
    return bpy.context.temp_override(window=window, screen=window.screen, area=area, region=region)


def _frame_camera(scene) -> None:
    points = [obj.matrix_world @ Vector(corner) for obj in scene.objects if obj.type == "MESH"
              for corner in obj.bound_box]
    low = Vector(min(p[i] for p in points) for i in range(3))
    high = Vector(max(p[i] for p in points) for i in range(3))
    centre, size = (low + high) / 2, (high - low).length
    camera = bpy.data.objects.new("WOR-2494 Camera", bpy.data.cameras.new("WOR-2494 Camera"))
    scene.collection.objects.link(camera)
    camera.location = centre + Vector((1.0, -1.3, 0.55)).normalized() * size * 1.1
    camera.rotation_euler = (centre - camera.location).to_track_quat("-Z", "Y").to_euler()
    scene.camera = camera


def _render(scene, name: str) -> None:
    scene.render.filepath = str(OUT / f"{name}.png")
    bpy.ops.render.render(write_still=True)


def _finish(reason: str) -> None:
    scene = bpy.context.scene
    ticks = state["ticks"]
    gaps = [b - a for a, b in zip(ticks, ticks[1:])]
    state.update(reason=reason, export_seconds=state.get("end", ticks[-1]) - state["t0"],
                 max_gap_seconds=max(gaps) if gaps else None, tick_count=len(ticks))
    index = Path(package.export_root) / "Data/skyboxes.json"
    state["index_written"] = index.is_file()
    if reason == "done" and index.is_file():
        state["systems"] = [sky.system for sky in system_skies(package.export_root)]
        with _window_override():
            setattr(scene, SCENE_SYSTEM_SKY_PROP, SYSTEM)
            setattr(scene, SCENE_STAR_DIRECTION_PROP, DIRECTION)
            setattr(scene, SCENE_STAR_LAMP_PROP, True)
        lamp = bpy.data.objects.get(STAR_LAMP_NAME)
        state["world"] = scene.world.name if scene.world else None
        state["settings"] = {
            "strength": getattr(scene, SCENE_STAR_STRENGTH_PROP),
            "color": list(getattr(scene, SCENE_STAR_COLOR_PROP)),
            "direction": list(getattr(scene, SCENE_STAR_DIRECTION_PROP)),
        }
        state["lamp"] = None if lamp is None else {
            "type": lamp.data.type, "energy": lamp.data.energy, "color": list(lamp.data.color),
            "rotation": list(lamp.rotation_euler),
        }
        scene.render.engine = "CYCLES"
        state["render_rule"] = apply_render_rule(scene.cycles, 64, bpy.context.preferences.addons["cycles"].preferences)
        scene.cycles.device = "GPU" if state["render_rule"]["denoiser_gpu"] else "CPU"
        scene.render.resolution_x, scene.render.resolution_y, scene.render.resolution_percentage = 1280, 720, 100
        _frame_camera(scene)
        _render(scene, "lamp_on")
        with _window_override():
            setattr(scene, SCENE_STAR_LAMP_PROP, False)
        state["lamp_after_off"] = bpy.data.objects.get(STAR_LAMP_NAME) is not None
        _render(scene, "lamp_off")
    (OUT / "result.json").write_text(json.dumps(state, indent=2), encoding="utf-8")
    bpy.ops.wm.quit_blender()


def _monitor():
    wm = bpy.context.window_manager
    now = time.perf_counter()
    state["ticks"].append(now)
    if wm.starbreaker_import_progress_active:
        text = wm.starbreaker_import_progress_description
        if not state["texts"] or state["texts"][-1] != text:
            state["texts"].append(text)
        state["seen_active"] = True
    elif state.get("seen_active"):
        state["end"] = now
        state["final_text"] = wm.starbreaker_import_progress_description
        bpy.app.timers.register(lambda: _finish("done"), first_interval=0.2)
        return None
    if now - state["t0"] > TIMEOUT_SECONDS:
        _finish("timeout")
        return None
    return 0.02


def _start():
    window = bpy.context.window_manager.windows[0]
    window.event_simulate("ESC", "PRESS")  # close a first-run splash
    window.event_simulate("ESC", "RELEASE")
    bpy.app.timers.register(_press, first_interval=0.5)
    return None


def _press():
    state["t0"] = time.perf_counter()
    state["ticks"].append(state["t0"])
    with _window_override():
        state["invoke"] = sorted(bpy.ops.starbreaker.export_system_skies("INVOKE_DEFAULT"))
    bpy.app.timers.register(_monitor, first_interval=0.0)
    return None


bpy.app.timers.register(_start, first_interval=1.0)
