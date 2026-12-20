"""The progress of a running StarBreaker call, seen in every editor (WOR-1912).

Every timer that waits on a `cli_job.CliJob` (`operators._tick`: build, armour
and clothes swaps, gear; `choices_export._tick`: the choices count) shows its
call here: a line with a Cancel button in the status bar of every window
(`draw_statusbar`), and the same line in a box at the bottom of every 3D view
(`draw_overlay`, drawn with the theme's tooltip colours and the UI font size),
so it is seen also with the builder panel closed.

`begin(key, label, cancel_operator)` adds a line, `update(key, ...)` sets its
text each tick (`status_text`: stage, elapsed seconds, last log line), and
`end(key, message, level)` turns it into the result (a check mark, or a
warning / error icon) for `RESULT_SECONDS`, then a timer removes it. Blender
gives no report banner to an operator that Python calls, so the result stays
here. Nothing blocks the UI: the timers keep polling and the user keeps
working. `key` names the call, so several show at once (WOR-1918: a build, a
count and each outfit change): one line each with its own Cancel button
(`cancel_args`, e.g. the call's key), at most `MAX_LINES` of them, with the
count of running calls (`count_text`) when more than one runs.
"""

from __future__ import annotations

import re
import time
from dataclasses import dataclass

import bpy

RESULT_SECONDS = 8.0  # how long the result line stays
MAX_LINES = 4  # lines shown; the others are counted ("+ 2 more")
ICONS = {"": "SORTTIME", "INFO": "CHECKMARK", "WARNING": "ERROR", "ERROR": "CANCEL"}
# The `env_logger` prefix of a program log line: "[<time> <LEVEL> <module>] ".
_LOG_PREFIX = re.compile(r"^\[[^\]]*\]\s*")


@dataclass
class Line:
    label: str
    cancel_operator: str
    text: str
    level: str = ""  # "" while the call runs; then INFO, WARNING or ERROR
    until: float = 0.0  # when the result line goes
    cancel_args: dict | None = None  # properties of the Cancel operator
    short: str = ""  # the text with no log line (the status bar when several calls run)


_lines: dict[str, Line] = {}
_overlay = None  # the `SpaceView3D` draw handler


def status_text(label: str, elapsed: float, detail: str = "", cancelling: bool = False) -> str:
    """'<stage> ... <s> s  (<last log line>)'; the stage is "Cancelling" once cancel was asked."""
    state = "Cancelling" if cancelling else label
    detail = _LOG_PREFIX.sub("", detail)
    return f"{state} ... {elapsed:.0f} s" + (f"  ({detail})" if detail else "")


def lines() -> list[Line]:
    return list(_lines.values())


def count_text() -> str:
    """'<n> StarBreaker calls running' when more than one runs, else ""."""
    running = sum(1 for line in _lines.values() if not line.level)
    return f"{running} StarBreaker calls running" if running > 1 else ""


def shown(running_only: bool = False) -> tuple[list[Line], int]:
    """The lines to draw (running ones first) and how many more there are."""
    found = [line for line in _lines.values() if not line.level]
    if not running_only:
        found += [line for line in _lines.values() if line.level]
    return found[:MAX_LINES], max(0, len(found) - MAX_LINES)


def running(key: str) -> bool:
    line = _lines.get(key)
    return line is not None and not line.level


def _redraw() -> None:
    """Redraw every area. The status bar is a window's global area: it is not in
    `screen.areas`, and without this it keeps the old text until the mouse moves.
    `Window.global_areas` is new in the Python API (5.1 lacks it, 5.3 has it); the add-on
    supports Blender from 4.2, so an older window redraws its screen areas only."""
    for window in getattr(bpy.context.window_manager, "windows", []):
        for area in [*window.screen.areas, *getattr(window, "global_areas", ())]:
            area.tag_redraw()


def begin(key: str, label: str, cancel_operator: str = "", cancel_args: dict | None = None) -> None:
    """Show the call `key` ("starting StarBreaker ..." until the first `update`)."""
    _lines[key] = Line(label, cancel_operator, f"{label}: starting StarBreaker ...", cancel_args=cancel_args)
    _redraw()


def update(key: str, elapsed: float, detail: str = "", cancelling: bool = False) -> None:
    if not running(key):
        return
    line = _lines[key]
    line.text = status_text(line.label, elapsed, detail, cancelling)
    line.short = status_text(line.label, elapsed, "", cancelling)
    _redraw()


def end(key: str, message: str, level: str = "INFO") -> None:
    """Show `message` (`INFO`, `WARNING` or `ERROR`) in place of the call `key` for
    `RESULT_SECONDS`; with no message, remove the line at once."""
    if not running(key):
        return
    if not message:
        del _lines[key]
    else:
        _lines[key] = Line(_lines[key].label, "", message, level, time.monotonic() + RESULT_SECONDS)
        if not bpy.app.timers.is_registered(_expire):
            bpy.app.timers.register(_expire, first_interval=RESULT_SECONDS)
    _redraw()


def _expire() -> float | None:
    """Timer: remove the result lines whose time is over."""
    now = time.monotonic()
    for key in [k for k, line in _lines.items() if line.level and line.until <= now]:
        del _lines[key]
    _redraw()
    left = [line.until for line in _lines.values() if line.level]
    return max(min(left) - now, 0.1) if left else None


def draw_lines(layout: bpy.types.UILayout, running_only: bool = False, short: bool = False) -> None:
    """One row per shown call: its text and its Cancel button; the count first.
    `short` with several calls: no log lines, so each Cancel button fits."""
    count = count_text()
    if count:
        layout.label(text=count, icon="SORTTIME")
    found, more = shown(running_only)
    for line in found:
        row = layout.row(align=True)
        row.label(text=line.short if count and short and line.short else line.text, icon=ICONS[line.level])
        if line.cancel_operator:
            op = row.operator(line.cancel_operator, text="Cancel", icon="X")
            for name, value in (line.cancel_args or {}).items():
                setattr(op, name, value)
    if more:
        layout.label(text=f"+ {more} more")


def draw_statusbar(self, context: bpy.types.Context) -> None:
    """`STATUSBAR_HT_header` draw function: one line (and Cancel button) per call."""
    draw_lines(self.layout, short=True)


def overlay_texts() -> list[str]:
    found, more = shown()
    count = count_text()
    return ([count] if count else []) + [f"StarBreaker: {line.text}" for line in found] + (
        [f"StarBreaker: + {more} more"] if more else [])


def draw_overlay() -> None:
    """`SpaceView3D` POST_PIXEL handler: the lines in a box at the bottom centre."""
    texts = overlay_texts()
    if not texts:
        return
    import blf
    import gpu
    from gpu_extras.batch import batch_for_shader

    context = bpy.context
    prefs = context.preferences
    colours = prefs.themes[0].user_interface.wcol_tooltip
    font = 0
    blf.size(font, prefs.ui_styles[0].widget.points * prefs.system.ui_scale)
    line_height = blf.dimensions(font, "Xg")[1] * 1.6
    pad = line_height / 2
    width = max(blf.dimensions(font, text)[0] for text in texts) + 2 * pad
    height = line_height * len(texts) + pad
    x0 = (context.region.width - width) / 2
    y0 = line_height  # one line above the region's bottom edge
    corners = ((x0, y0), (x0 + width, y0), (x0 + width, y0 + height), (x0, y0 + height))
    shader = gpu.shader.from_builtin("UNIFORM_COLOR")
    batch = batch_for_shader(shader, "TRIS", {"pos": corners}, indices=((0, 1, 2), (0, 2, 3)))
    gpu.state.blend_set("ALPHA")
    shader.uniform_float("color", tuple(colours.inner))
    batch.draw(shader)
    gpu.state.blend_set("NONE")
    blf.color(font, *colours.text, 1.0)
    for row, text in enumerate(reversed(texts)):
        blf.position(font, x0 + pad, y0 + pad + row * line_height, 0)
        blf.draw(font, text)


def register() -> None:
    global _overlay
    bpy.types.STATUSBAR_HT_header.append(draw_statusbar)
    _overlay = bpy.types.SpaceView3D.draw_handler_add(draw_overlay, (), "WINDOW", "POST_PIXEL")


def unregister() -> None:
    global _overlay
    _lines.clear()
    if bpy.app.timers.is_registered(_expire):
        bpy.app.timers.unregister(_expire)
    if _overlay is not None:
        bpy.types.SpaceView3D.draw_handler_remove(_overlay, "WINDOW")
        _overlay = None
    bpy.types.STATUSBAR_HT_header.remove(draw_statusbar)
