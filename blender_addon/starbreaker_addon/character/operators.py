"""Blender side of the link to StarBreaker: start, poll and cancel `character build`.

`start_build` starts one `starbreaker character build` child process
(`cli_job.CliJob`) under a `key` and returns at once; `_tick`, a
`bpy.app.timers` function, polls every running call so Blender does not
freeze. Several calls run at once (WOR-1918): the new-character build
(`PROGRESS_KEY`) and the outfit changes (`armour_ops`, one key per call). Each
call asks the kept `character serve` process first (`cli_server`, WOR-2002): a new
character whose package is already exported is imported with no export (WOR-2045).
`STARBREAKER_OT_character_build_cancel` ends one call (its `key`) or all.
The state is on the window manager (`PROP_*` below, not saved in the
`.blend`); `draw_job_status` draws the running calls for the builder panel
(`panel.py`), and `progress` shows each one in the status bar and 3D views of
every window, then its result. A finished call leaves its JSON result in
`PROP_RESULT` (empty on a fault) and a plain message in `PROP_STATUS`; a
successful call then runs its `on_success` function (the panel's import into
the scene), a failed or cancelled one its `on_failure`.
`start_ship_again` runs `entity export-again` for a ship the same way (WOR-4575).
"""

from __future__ import annotations

import json
import os
import traceback
from dataclasses import dataclass
from typing import Callable

import bpy
from bpy.props import IntProperty, StringProperty

from . import app_link, progress
from .cli_command import InvalidRequest, ProgramNotFound, build_arguments, find_program, ship_again_arguments
from .cli_job import CliJob
from .cli_server import ServedJob, close_server
from .cli_result import BuildResult, parse_ship_result

PROP_RUNNING = "starbreaker_character_job_running"
PROP_STATUS = "starbreaker_character_job_status"
PROP_RESULT = "starbreaker_character_job_result"
POLL_SECONDS = 0.25
PROGRESS_KEY = "build"
LABEL = "Exporting the character"



@dataclass
class _Call:
    job: CliJob
    label: str
    on_success: Callable[[BuildResult], str] | None = None
    on_failure: Callable[[BuildResult], None] | None = None
    noun: str = "character"


_calls: dict[str, _Call] = {}  # running calls by progress key


def _prefs():
    """The add-on preferences, with the app's link paths in the empty ones (`app_link`)."""
    addon = bpy.context.preferences.addons.get(__package__.partition(".")[0])
    prefs = getattr(addon, "preferences", None)
    app_link.fill_preferences(prefs)
    return prefs


def _abspath(path: str) -> str:
    """The full path: the program runs in its own folder, not in the one of Blender."""
    return os.path.abspath(bpy.path.abspath(path)) if path else ""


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


def job_running(key: str | None = None) -> bool:
    """A call runs: the call `key`, or with no key any call."""
    if key is None:
        return bool(_calls)
    return key in _calls


def is_current_export(cls: type[bpy.types.Operator], context: bpy.types.Context) -> bool:
    """For the `poll` of a button that changes an item: False, with the reason, for a character of an old export."""
    from ..runtime.old_export import refusal
    from . import state

    message = refusal(state.get(context.scene).package_root)
    if message:
        cls.poll_message_set(message)
    return message is None


def _end(key: str, call: _Call, result: BuildResult) -> None:
    if not result.ok and not result.cancelled:
        # The program's log, for the user who opens the system console.
        print(f"StarBreaker {call.label!r} failed: {result.message}\n{call.job.log}")
    message, level = result.message, "INFO" if result.ok else "WARNING" if result.cancelled else "ERROR"
    try:
        if result.ok and call.on_success is not None:
            message = call.on_success(result) or message
        elif not result.ok and call.on_failure is not None:
            call.on_failure(result)
    except Exception as exc:  # noqa: BLE001 - shown as one plain line, logged in full
        traceback.print_exc()
        message = f"The {call.noun} was exported but could not be added to the scene: {exc}"
        _set_state(job_running(), message, "")
        progress.end(key, message, "ERROR")
        return
    _set_state(job_running(), message, json.dumps(result.data) if result.ok else "")
    progress.end(key, message, level)


def _tick() -> float | None:
    """Timer: update each call's status line; record each result when its call ends."""
    for key, call in list(_calls.items()):
        job = call.job
        result = job.poll()
        if result is None:
            progress.update(key, job.elapsed, job.last_log_line, job.cancelling)
            continue
        del _calls[key]
        _end(key, call, result)
    if not _calls:
        return None
    setattr(bpy.context.window_manager, PROP_RUNNING, True)
    return POLL_SECONDS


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
    on_failure: Callable[[BuildResult], None] | None = None,
    label: str = LABEL,
    key: str = PROGRESS_KEY,
) -> str:
    """Start one call under `key`; return "" or a plain message why it did not start.

    `on_success(result)` runs in the timer when the call succeeds; it returns
    the status message ("" keeps the result's), or raises with a plain message.
    `on_failure(result)` runs when it fails or is cancelled.
    `label` names the call in the progress line ("Changing the outfit").
    Calls under other keys keep running.
    """
    def job(program: str, data_p4k: str) -> CliJob:
        args = build_arguments(
            program,
            _abspath(export_root),
            package,
            chf=_abspath(chf),
            gender=gender,
            texture_mip=texture_mip,
            data_p4k=data_p4k,
            wear=wear,
            outfit=outfit,
            attach=attach,
            choices=choices,
            styles=styles,
        )
        # Every call goes to the kept `character serve` first (WOR-2002): it
        # answers a call that needs no export (an outfit change, or a new
        # character whose package the root holds: WOR-2045) with no new process;
        # one that needs an export runs `character build`.
        return ServedJob.start(args, data_p4k)

    return _start(key, label, job, on_success, on_failure)


def start_ship_again(
    export_root: str,
    scene: str,
    *,
    on_success: Callable[[BuildResult], str],
    on_failure: Callable[[BuildResult], None],
    label: str,
    key: str,
) -> str:
    """Start `entity export-again` for the package of `scene`; as `start_build`."""
    return _start(
        key, label,
        lambda program, data_p4k: CliJob.start(
            ship_again_arguments(program, export_root, scene, data_p4k=data_p4k), parse_ship_result),
        on_success, on_failure, noun="ship",
    )


def _start(key: str, label: str, job: Callable[[str, str], CliJob], on_success, on_failure, noun: str = "character") -> str:
    """Start `job(program, Data.p4k)` with the paths of the preferences, and its line and timer."""
    if job_running(key):
        return f"A {noun} export is running already."
    prefs = _prefs()
    try:
        program = find_program(getattr(prefs, "starbreaker_program", ""))
        data_p4k = _abspath(getattr(prefs, "data_p4k", ""))
        _calls[key] = _Call(job(program, data_p4k), label, on_success, on_failure, noun)
    except (ProgramNotFound, InvalidRequest) as exc:
        _set_state(job_running(), str(exc), "")
        return str(exc)
    except OSError as exc:
        message = f"The StarBreaker program could not start: {exc.strerror or exc}."
        _set_state(job_running(), message, "")
        return message
    _set_state(True, "Starting StarBreaker ...", "")
    progress.begin(key, label, STARBREAKER_OT_character_build_cancel.bl_idname, {"key": key})
    if not bpy.app.timers.is_registered(_tick):
        # Persistent: a call goes on when another file opens, and then its result must still be read.
        bpy.app.timers.register(_tick, first_interval=POLL_SECONDS, persistent=True)
    return ""


def cancel_build(key: str | None = None) -> None:
    """Cancel the call `key` (None: every call). Its line says so until it ends."""
    for name, call in _calls.items():
        if key is None or name == key:
            call.job.cancel()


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
    """Stop this StarBreaker call"""

    bl_idname = "starbreaker.character_build_cancel"
    bl_label = "Cancel"
    bl_options = {"INTERNAL"}

    key: StringProperty(name="Call", description="The call to stop (empty: all)", options={"HIDDEN"})  # type: ignore[assignment]

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return job_running()

    def execute(self, context: bpy.types.Context) -> set[str]:
        cancel_build(self.key or None)
        return {"FINISHED"}


def draw_job_status(layout: bpy.types.UILayout, context: bpy.types.Context) -> None:
    """The status lines: each running call with its Cancel button, or the last message."""
    wm = context.window_manager
    status = getattr(wm, PROP_STATUS, "")
    if job_running():
        progress.draw_lines(layout.column(align=True), running_only=True)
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
    for key, call in list(_calls.items()):
        call.job.cancel()
        progress.end(key, "")
    _calls.clear()
    close_server()
    if bpy.app.timers.is_registered(_tick):
        bpy.app.timers.unregister(_tick)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
    for name in (PROP_RUNNING, PROP_STATUS, PROP_RESULT):
        if hasattr(bpy.types.WindowManager, name):
            delattr(bpy.types.WindowManager, name)
