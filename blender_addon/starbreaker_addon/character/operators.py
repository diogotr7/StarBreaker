"""Blender side of the link to StarBreaker: start, poll and cancel `character build`.

`STARBREAKER_OT_character_build` starts one `starbreaker character build`
child process (`cli_job.CliJob`) and returns at once; `_tick`, a
`bpy.app.timers` function, polls it so Blender does not freeze.
`STARBREAKER_OT_character_build_cancel` ends it. The state is on the window
manager (`PROP_*` below, not saved in the `.blend`); `draw_job_status` draws it
for the builder panel (step X2b). A finished call leaves its JSON result in
`PROP_RESULT` (empty on a fault) and a plain message in `PROP_STATUS`.
At most one call runs at a time.
"""

from __future__ import annotations

import json

import bpy
from bpy.props import IntProperty, StringProperty

from .cli_command import InvalidRequest, ProgramNotFound, build_arguments, find_program
from .cli_job import CliJob

PROP_RUNNING = "starbreaker_character_job_running"
PROP_STATUS = "starbreaker_character_job_status"
PROP_RESULT = "starbreaker_character_job_result"
POLL_SECONDS = 0.25

_job: CliJob | None = None


def _prefs():
    addon = bpy.context.preferences.addons.get(__package__.partition(".")[0])
    return getattr(addon, "preferences", None)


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
    global _job
    job = _job
    if job is None:
        return None
    result = job.poll()
    if result is None:
        state = "Cancelling" if job.cancelling else "Exporting the character"
        detail = job.last_log_line
        status = f"{state} ... {job.elapsed:.0f} s" + (f"  ({detail})" if detail else "")
        _set_state(True, status)
        return POLL_SECONDS
    _job = None
    if not result.ok and not result.cancelled:
        # The program's log, for the user who opens the system console.
        print(f"StarBreaker character build failed: {result.message}\n{job.log}")
    _set_state(False, result.message, json.dumps(result.data) if result.ok else "")
    return None


def start_build(export_root: str, package: str, *, chf: str = "", gender: str = "", texture_mip: int = 0) -> str:
    """Start one call; return "" or a plain message why it did not start."""
    global _job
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
        )
        _job = CliJob.start(args)
    except (ProgramNotFound, InvalidRequest) as exc:
        _set_state(False, str(exc), "")
        return str(exc)
    except OSError as exc:
        message = f"The StarBreaker program could not start: {exc.strerror or exc}."
        _set_state(False, message, "")
        return message
    _set_state(True, "Starting StarBreaker ...", "")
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
        row = layout.row()
        row.label(text=status, icon="SORTTIME")
        row.operator(STARBREAKER_OT_character_build_cancel.bl_idname, text="Cancel", icon="X")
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
    global _job
    if _job is not None:
        _job.cancel()
        _job = None
    if bpy.app.timers.is_registered(_tick):
        bpy.app.timers.unregister(_tick)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
    for name in (PROP_RUNNING, PROP_STATUS, PROP_RESULT):
        if hasattr(bpy.types.WindowManager, name):
            delattr(bpy.types.WindowManager, name)
