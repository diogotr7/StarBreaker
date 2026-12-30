"""How long from a paint change to the first drawn picture, and to the finished one, in a window (WOR-3919, point 7 of the paint proof).

    python3 blender_addon/tests/window_probe.py -- --factory-startup --gpu-backend vulkan --window-geometry 0 0 1600 1000 \
        --python paint_first_draw.py -- <scene.blend> <out.json> [<addon>]

The viewport shows Material Preview. Each paint of the table is shown two times: the first time Blender compiles the shaders of that paint.
``change``: the paint change alone, with no closing pass. ``first``: change + the first draw. ``ready``: until no shader compiles.
The CPU draws (``window_probe.py``): compare the times only with other runs of this kind, never with a GPU.
"""

from __future__ import annotations

import json
from pathlib import Path
import sys
import time
import traceback

import bpy

SCRIPTS = Path(__file__).resolve().parent
sys.path[:0] = [str(SCRIPTS), str(SCRIPTS.parent / "tests")]
from fleet_compare_table import no_builder  # noqa: E402
import window_probe  # noqa: E402

window_probe.require_no_gpu()

LIMIT = 300  # seconds that the shaders of one paint may take


def draw() -> None:
    bpy.ops.wm.redraw_timer(type="DRAW_WIN_SWAP", iterations=1)


def until_ready() -> None:
    end, quiet = time.time() + LIMIT, 0
    while quiet < 3:
        if time.time() > end:
            raise TimeoutError(f"shaders still compile after {LIMIT} s")
        busy = bpy.app.is_job_running("SHADER_COMPILATION")
        draw()
        quiet = 0 if busy else quiet + 1


def measure(scene: str, addon: str) -> dict:
    sys.path.insert(0, addon)
    import starbreaker_addon
    from starbreaker_addon.runtime import package_ops, package_passes, paint_table

    starbreaker_addon.register()
    start = time.time()
    bpy.ops.wm.open_mainfile(filepath=scene, load_ui=False)
    root, = [obj for obj in bpy.data.objects if obj.get("starbreaker_package_root")]
    package_passes.complete_package(bpy.context, root)
    report = {"blender": bpy.app.version_string, "load": round(time.time() - start, 2), "paints": []}
    window = bpy.context.window_manager.windows[0]
    area = max((a for a in window.screen.areas if a.type == "VIEW_3D"), key=lambda a: a.width * a.height)
    region = next(r for r in area.regions if r.type == "WINDOW")
    with bpy.context.temp_override(window=window, area=area, region=region):
        area.spaces.active.shading.type = "MATERIAL"
        bpy.ops.view3d.view_all()
        until_ready()
        report["load_to_ready"] = round(time.time() - start, 2)
        paints = [paint.id for paint in paint_table.paint_list(root)]
        own = paint_table.active_paint_id(root)
        for again in (False, True):
            for paint in [p for p in paints if p != own] + [own]:
                start = time.time()
                with no_builder():
                    slots = package_ops.apply_paint_to_package_root(bpy.context, root, paint)
                change = time.time() - start
                draw()
                first = time.time() - start
                until_ready()
                report["paints"].append({"paint": paint, "again": again, "slots": slots, "change": round(change, 2), "first": round(first, 2),
                                         "ready": round(time.time() - start, 2)})
        draws = time.time()
        for _ in range(5):
            draw()
        report["one_draw"] = round((time.time() - draws) / 5, 3)
        bpy.ops.screen.screenshot(filepath=str(Path(sys.argv[-1] if sys.argv[-1].endswith(".json") else sys.argv[-2]).with_suffix(".png")))
    return report


def main() -> None:
    scene, out, *addon = sys.argv[sys.argv.index("--") + 1:]
    try:
        report = measure(scene, addon[0] if addon else str(SCRIPTS.parent))
    except BaseException:  # noqa: BLE001  the window would stay open: the caller reads the reason
        report = {"error": traceback.format_exc()}
    Path(out).write_text(json.dumps(report, indent=1), encoding="utf-8")
    bpy.ops.wm.quit_blender()


bpy.app.timers.register(main, first_interval=1.0)
