"""Section 1 "Choices" export option and its size line (WOR-1671).

The character state's `choice_set` (From the file / Selected styles / All for
this sex) and `choice_styles` (comma-separated option ids for "Selected") go
to `character build` as `--choices` and `--style` (`choice_request`). When
either changes, `request_estimate` starts `starbreaker character choices` for
the character's source (the scene's character, else each gender) in the
background (`cli_job.CliJob`, polled by the timer `_tick`; Blender never
waits) and `draw_choices` draws its line, "N extra options, about X MB"
(`choices_estimate`). `progress` shows the running count in the status bar,
with a Cancel button, and its lines as the result at the end. The state of the
estimate is not saved.
"""

from __future__ import annotations

import bpy

from . import operators, progress, state
from .choices_estimate import parse_estimate
from .cli_command import GENDERS, InvalidRequest, ProgramNotFound, choices_arguments, find_program, style_list
from .cli_job import CliJob

FILE, SELECTED = "file", "selected"  # `state.choice_set` values (`cli_command.CHOICE_SETS`)
PROGRESS_KEY = "choices"
LABEL = "Counting the extra options"

_queue: list[tuple[str, list[str]]] = []  # (line title, arguments) still to run
_job: tuple[str, CliJob] | None = None
_lines: list[str] = []
_key: tuple = ()


def choice_request(character) -> tuple[str, list[str]]:
    """The `--choices` set and the `--style` ids of the state."""
    styles = style_list(character.choice_styles) if character.choice_set == SELECTED else []
    return character.choice_set, styles


def _sources(character) -> list[tuple[str, dict]]:
    """(line title, `chf` or `gender`) of each character to count for."""
    record = character.build if character.package_root is not None else None
    if record:
        source = record.get("source") or {}
        if source.get("kind") == "chf" and source.get("file"):
            return [("", {"chf": str(source["file"])})]
        if record.get("gender"):
            return [("", {"gender": str(record["gender"]).lower()})]
    return [(gender.title() + ": ", {"gender": gender}) for gender in GENDERS]


def _redraw() -> None:
    for window in getattr(bpy.context.window_manager, "windows", []):
        for area in window.screen.areas:
            area.tag_redraw()


def _stop() -> None:
    global _job
    _queue.clear()
    if _job is not None:
        _job[1].cancel()
        _job = None
    progress.end(PROGRESS_KEY, "")


def _start_next() -> None:
    global _job
    while _queue:
        title, args = _queue.pop(0)
        try:
            _job = (title, CliJob.start(args, parse_estimate))
        except OSError as exc:
            _lines.append(f"{title}the size cannot be counted: {exc.strerror or exc}")
            continue
        if not progress.running(PROGRESS_KEY):
            progress.begin(PROGRESS_KEY, LABEL, STARBREAKER_OT_character_choices_cancel.bl_idname)
        if not bpy.app.timers.is_registered(_tick):
            bpy.app.timers.register(_tick, first_interval=operators.POLL_SECONDS)
        return


def _tick() -> float | None:
    """Timer: record the line of a finished count and start the next."""
    global _job
    if _job is None:
        return None
    title, job = _job
    result = job.poll()
    if result is None:
        progress.update(PROGRESS_KEY, job.elapsed, job.last_log_line, job.cancelling)
        return operators.POLL_SECONDS
    _job = None
    if not result.cancelled:
        _lines.append(title + result.message)
    _start_next()
    _redraw()
    if _job is None:
        progress.end(PROGRESS_KEY, " ".join(_lines))
    return operators.POLL_SECONDS if _job is not None else None


def request_estimate(context: bpy.types.Context) -> None:
    """Count the choices of the state's set for the character's source, in the background."""
    global _key
    character = state.get(context.scene)
    _stop()
    _lines.clear()
    choice_set, styles = choice_request(character)
    sources = _sources(character)
    _key = (choice_set, tuple(styles), tuple(str(s) for _, s in sources))
    if choice_set == FILE:
        _redraw()
        return
    prefs = operators._prefs()
    try:
        program = find_program(operators._abspath(getattr(prefs, "starbreaker_program", "")))
        p4k = operators._abspath(getattr(prefs, "data_p4k", ""))
        for title, source in sources:
            _queue.append((title, choices_arguments(program, data_p4k=p4k, choices=choice_set, styles=styles, **source)))
    except (ProgramNotFound, InvalidRequest) as exc:
        _lines.append(str(exc))
        return
    _start_next()
    _redraw()


def _on_change(self, context: bpy.types.Context) -> None:
    request_estimate(context)


class STARBREAKER_OT_character_choices_estimate(bpy.types.Operator):
    """Count the extra styles and patterns of this choice and their size again"""

    bl_idname = "starbreaker.character_choices_estimate"
    bl_label = "Count Again"
    bl_options = {"INTERNAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        request_estimate(context)
        return {"FINISHED"}


class STARBREAKER_OT_character_choices_cancel(bpy.types.Operator):
    """Stop counting the extra styles and patterns"""

    bl_idname = "starbreaker.character_choices_cancel"
    bl_label = "Cancel"
    bl_options = {"INTERNAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        _stop()
        self.report({"WARNING"}, "The count of the extra options was cancelled.")
        return {"FINISHED"}


def draw_choices(layout: bpy.types.UILayout, character) -> None:
    column = layout.column(align=True)
    column.label(text="Face choices:")
    column.prop(character, "choice_set", text="")
    if character.choice_set == SELECTED:
        column.prop(character, "choice_styles", text="", icon="SORTALPHA")
    if character.choice_set == FILE:
        return
    choice_set, styles = choice_request(character)
    current = _key == (choice_set, tuple(styles), tuple(str(s) for _, s in _sources(character)))
    lines = layout.column(align=True)
    if not current:
        lines.operator(STARBREAKER_OT_character_choices_estimate.bl_idname, text="Count the size", icon="FILE_REFRESH")
        return
    for line in _lines:
        lines.label(text=line, icon="INFO")
    if _job is not None or _queue:
        lines.label(text="Counting the extra options ...", icon="SORTTIME")


CLASSES = (STARBREAKER_OT_character_choices_estimate, STARBREAKER_OT_character_choices_cancel)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    _stop()
    if bpy.app.timers.is_registered(_tick):
        bpy.app.timers.unregister(_tick)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
