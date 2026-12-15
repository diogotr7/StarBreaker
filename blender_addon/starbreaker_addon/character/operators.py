"""Blender side of the link to StarBreaker: start, poll and cancel `character build`.

`STARBREAKER_OT_character_build` starts one `starbreaker character build`
child process (`cli_job.CliJob`) and returns at once; `_tick`, a
`bpy.app.timers` function, polls it so Blender does not freeze.
`STARBREAKER_OT_character_build_cancel` ends it. The state is on the window
manager (`PROP_*` below, not saved in the `.blend`); `draw_job_status` draws it
for the builder panel (`panel.py`), and `progress` shows the running call in
the status bar and 3D views of every window, then its result. A finished call leaves its JSON result in
`PROP_RESULT` (empty on a fault) and a plain message in `PROP_STATUS`; a
successful call then runs the `on_success` function given to `start_build`
(the panel's import into the scene). At most one call runs at a time.
"""

from __future__ import annotations

import json
import traceback
from typing import Callable

import bpy
from bpy.props import IntProperty, StringProperty

from . import app_link, progress
from .cli_command import InvalidRequest, ProgramNotFound, build_arguments, find_program
from .cli_job import CliJob
from .cli_result import BuildResult

PROP_RUNNING = "starbreaker_character_job_running"
PROP_STATUS = "starbreaker_character_job_status"
PROP_RESULT = "starbreaker_character_job_result"
POLL_SECONDS = 0.25
PROGRESS_KEY = "build"
LABEL = "Exporting the character"

_job: CliJob | None = None
_on_success: Callable[[BuildResult], str] | None = None
_label = LABEL


def _prefs():
    """The add-on preferences, with the app's link paths in the empty ones (`app_link`)."""
    addon = bpy.context.preferences.addons.get(__package__.partition(".")[0])
    prefs = getattr(addon, "preferences", None)
    app_link.fill_preferences(prefs)
    return prefs


def _abspath(path: str) -> str:
    return bpy.path.abspath(path) if path else ""


def _redraw() -> None:
    wm = bpy.context.window_manager
    for window in getattr(wm, "windows", []):
        for area in window.screen.areas:
            area.tag_redraw()


def _set_state(running: bool, status: str, result: str | None = None) -> None:
    wm = bpy.context.window_manager
    setattr(wm, PROP_RUNNING, running)
    setattr(wm, PROP_STATUS, status)
    if result is not None:
        setattr(wm, PROP_RESULT, result)
    _redraw()


def job_running() -> bool:
    return _job is not None and _job.result is None


def _tick() -> float | None:
    """Timer: update the status line; record the result when the call ends."""
    global _job, _on_success
    job = _job
    if job is None:
        return None
    result = job.poll()
    if result is None:
        progress.update(PROGRESS_KEY, job.elapsed, job.last_log_line, job.cancelling)
        _set_state(True, progress.status_text(_label, job.elapsed, job.last_log_line, job.cancelling))
        return POLL_SECONDS
    _job = None
    on_success, _on_success = _on_success, None
    if not result.ok and not result.cancelled:
        # The program's log, for the user who opens the system console.
        print(f"StarBreaker character build failed: {result.message}\n{job.log}")
    message = result.message
    if result.ok and on_success is not None:
        try:
            message = on_success(result) or message
        except Exception as exc:  # noqa: BLE001 - shown as one plain line, logged in full
            traceback.print_exc()
            message = f"The character was exported but could not be added to the scene: {exc}"
            _set_state(False, message, "")
            progress.end(PROGRESS_KEY, message, "ERROR")
            return None
    _set_state(False, message, json.dumps(result.data) if result.ok else "")
    progress.end(PROGRESS_KEY, message, "INFO" if result.ok else "WARNING" if result.cancelled else "ERROR")
    return None


def start_build(
    export_root: str,
    package: str,
    *,
    chf: str = "",
    gender: str = "",
    texture_mip: int = 0,
    wear: list[str] | None = None,
    outfit: bool = False,
    attach: list[str] | None = None,
    choices: str = "",
    styles: list[str] | None = None,
    on_success: Callable[[BuildResult], str] | None = None,
    label: str = LABEL,
) -> str:
    """Start one call; return "" or a plain message why it did not start.

    `on_success(result)` runs in the timer when the call succeeds; it returns
    the status message ("" keeps the result's), or raises with a plain message.
    `label` names the call in the progress line ("Changing the outfit").
    """
    global _job, _on_success, _label
    if job_running():
        return "A character export is running already."
    prefs = _prefs()
    try:
        program = find_program(_abspath(getattr(prefs, "starbreaker_program", "")))
        args = build_arguments(
            program,
            _abspath(export_root),
            package,
            chf=_abspath(chf),
            gender=gender,
            texture_mip=texture_mip,
            data_p4k=_abspath(getattr(prefs, "data_p4k", "")),
            wear=wear,
            outfit=outfit,
            attach=attach,
            choices=choices,
            styles=styles,
        )
        _job = CliJob.start(args)
        _on_success = on_success
        _label = label
    except (ProgramNotFound, InvalidRequest) as exc:
        _set_state(False, str(exc), "")
        return str(exc)
    except OSError as exc:
        message = f"The StarBreaker program could not start: {exc.strerror or exc}."
        _set_state(False, message, "")
        return message
    _set_state(True, "Starting StarBreaker ...", "")
    progress.begin(PROGRESS_KEY, label, STARBREAKER_OT_character_build_cancel.bl_idname)
    bpy.app.timers.register(_tick, first_interval=POLL_SECONDS)
    return ""


def cancel_build() -> None:
    if _job is not None:
        _job.cancel()


class STARBREAKER_OT_character_build(bpy.types.Operator):
    """Export a character with the StarBreaker program (Blender stays usable)"""

    bl_idname = "starbreaker.character_build"
    bl_label = "Export Character"
    bl_options = {"INTERNAL"}

    export_root: StringProperty(name="Export folder", subtype="DIR_PATH")  # type: ignore[assignment]
    package: StringProperty(name="Name")  # type: ignore[assignment]
    chf: StringProperty(name="Character file", subtype="FILE_PATH")  # type: ignore[assignment]
    gender: StringProperty(name="Gender", description="male or female, when no file is given")  # type: ignore[assignment]
    texture_mip: IntProperty(name="Texture mip", default=0, min=0)  # type: ignore[assignment]

    def execute(self, context: bpy.types.Context) -> set[str]:
        message = start_build(
            self.export_root,
            self.package,
            chf=self.chf,
            gender=self.gender,
            texture_mip=self.texture_mip,
        )
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


class STARBREAKER_OT_character_build_cancel(bpy.types.Operator):
    """Stop the running character export"""

    bl_idname = "starbreaker.character_build_cancel"
    bl_label = "Cancel"
    bl_options = {"INTERNAL"}

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return job_running()

    def execute(self, context: bpy.types.Context) -> set[str]:
        cancel_build()
        return {"FINISHED"}


def draw_job_status(layout: bpy.types.UILayout, context: bpy.types.Context) -> None:
    """The status line: the running call with a Cancel button, or the last message."""
    wm = context.window_manager
    status = getattr(wm, PROP_STATUS, "")
    if getattr(wm, PROP_RUNNING, False):
        column = layout.column(align=True)
        column.label(text=status, icon="SORTTIME")
        column.operator(STARBREAKER_OT_character_build_cancel.bl_idname, text="Cancel", icon="X")
    elif status:
        icon = "CHECKMARK" if getattr(wm, PROP_RESULT, "") else "ERROR"
        layout.label(text=status, icon=icon)


CLASSES = (STARBREAKER_OT_character_build, STARBREAKER_OT_character_build_cancel)


def register() -> None:
    wm = bpy.types.WindowManager
    wm.starbreaker_character_job_running = bpy.props.BoolProperty(default=False)
    wm.starbreaker_character_job_status = StringProperty(default="")
    wm.starbreaker_character_job_result = StringProperty(default="")
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    global _job, _on_success
    _on_success = None
    if _job is not None:
        _job.cancel()
        _job = None
    progress.end(PROGRESS_KEY, "")
    if bpy.app.timers.is_registered(_tick):
        bpy.app.timers.unregister(_tick)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
    for name in (PROP_RUNNING, PROP_STATUS, PROP_RESULT):
        if hasattr(bpy.types.WindowManager, name):
            delattr(bpy.types.WindowManager, name)
