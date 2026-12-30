"""The StarBreaker panel of a ship draws after a load and after each paint change, in a real window (WOR-4563).

``python3 window_probe.py -- --factory-startup --enable-event-simulate --python panel_draw_screens.py -- <scene.blend> <out folder>``

``blender -b`` draws nothing and lets a panel write to the file, so no headless probe finds a write in a draw.
Prints one
``DRAW`` line for each state and ends with ``PASS`` or ``FAIL``; the last picture goes to the folder. An error that Blender
prints for a timer is in the output of Blender: look for ``Error:`` there too.
"""

from __future__ import annotations

import sys
import time
from pathlib import Path

import bpy

TESTS = Path(__file__).resolve().parent
sys.path[:0] = [str(TESTS), str(TESTS.parent)]
import blender_user_config  # noqa: E402
import window_probe  # noqa: E402

blender_user_config.require_own()
window_probe.require_no_gpu()
import starbreaker_addon  # noqa: E402
from starbreaker_addon import ui  # noqa: E402
from starbreaker_addon.runtime import paint_table  # noqa: E402

BLEND, OUT = (Path(value).resolve() for value in sys.argv[sys.argv.index("--") + 1:])
LIST = "starbreaker_shared_glow_control"
draws: list[str] = []
failed: list[str] = []
real_draw = ui.STARBREAKER_PT_tools.draw


def draw(self, context) -> None:
    try:
        real_draw(self, context)
        draws.append("" if ui._package_root_from_context(context) else "no package is selected")
    except Exception as error:
        draws.append(f"{type(error).__name__}: {error}")
        raise


ui.STARBREAKER_PT_tools.draw = draw


def check(state: str) -> None:
    """Draw the window. The panel must draw to its end, with no error."""
    del draws[:]
    window = bpy.context.window_manager.windows[0]
    with bpy.context.temp_override(window=window):
        bpy.ops.wm.redraw_timer(type="DRAW_WIN_SWAP", iterations=1)
    errors = sorted({text for text in draws if text})
    print("DRAW", state, len(draws), errors, flush=True)
    if errors or not draws:
        failed.append(state)


def steps():
    root = ui._loaded_package_roots(bpy.data.objects)[0]
    yield "load"
    for paint in paint_table.paint_list(root):
        print("PAINT", bpy.ops.starbreaker.apply_paint(paint_id=paint.id), flush=True)
        yield paint.id
    root.pop(LIST, None)  # a file that was saved after the fault has none
    yield "no list"


def tab_is_open() -> bool:
    """The add-on opens its tab in a timer, after the first draw of the sidebar: how soon depends on the speed of the draw."""
    areas = bpy.context.window_manager.windows[0].screen.areas
    return any(region.active_panel_category == "StarBreaker"
               for area in areas if area.type == "VIEW_3D" for region in area.regions if region.type == "UI")


def run() -> float | None:
    if not tab_is_open() and time.monotonic() < tab_deadline:
        return 0.5
    try:
        state = next(running)
    except StopIteration:
        with bpy.context.temp_override(window=bpy.context.window_manager.windows[0]):
            bpy.ops.screen.screenshot(filepath=str(OUT / "panel.png"))
        print("FAIL" if failed else "PASS", failed, flush=True)
        bpy.ops.wm.quit_blender()  # not ``os._exit``: it loses what Blender itself printed
        return None
    check(state)
    return 0.3


OUT.mkdir(parents=True, exist_ok=True)
starbreaker_addon.register()
bpy.ops.wm.open_mainfile(filepath=str(BLEND))
window = bpy.context.window_manager.windows[0]
for value in ("PRESS", "RELEASE"):
    window.event_simulate("ESC", value)  # the splash
running = steps()
tab_deadline = time.monotonic() + 60  # then the check of "load" fails
bpy.app.timers.register(run, first_interval=4.0, persistent=True)  # after the timers of the load
