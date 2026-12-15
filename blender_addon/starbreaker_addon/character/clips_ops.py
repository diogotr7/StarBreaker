"""Section 6 "Pose and animation" of the panel: the game's clips on the character (WOR-2076).

`draw_poses` draws the section. The character's gender is its build record's
(`clips.gender_of`); its catalogue is `<export root>/character_clips_<gender>.json`
(`clips.load_catalogue`). With none, "Load poses and animations"
(`STARBREAKER_OT_character_clips_load`) runs `starbreaker character clips
--root R --gender G --json` to write it. Then: the clip button (a search
pop-up over the catalogue's playable clips, `STARBREAKER_OT_character_clip_pick`,
"group / name (N frames)"), the frame of the pose, and "Apply pose", "Play
animation" (`STARBREAKER_OT_character_clip_apply`, `mode`) and "Rest pose"
(`STARBREAKER_OT_character_rest_pose`). A clip whose asset file is in the
export root goes on at once (`clips_scene`); a missing one runs the command
with `--clip <id>` first and goes on when the result arrives.

The command runs as `choices_export.py` runs `character choices`: its own
`cli_job.CliJob` polled by the timer `_tick` (Blender never waits), one call
at a time, its progress and result in the status bar (`progress`, with a
Cancel button) and the last result as the section's status line. A result
that arrives in a timer makes its own undo step.
"""

from __future__ import annotations

from pathlib import Path
from typing import Callable

import bpy
from bpy.props import EnumProperty, StringProperty

from . import armour_ops, clips, clips_scene, operators, progress, state
from .cli_command import InvalidRequest, ProgramNotFound, clips_arguments, find_program
from .cli_job import CliJob
from .cli_result import BuildResult
from .picture import armature_of

PROGRESS_KEY = "clips"
POSE, PLAY = "POSE", "PLAY"
LABELS = {None: "Writing the pose and animation list", POSE: "Writing the pose", PLAY: "Writing the animation"}

_job: tuple[CliJob, Callable[[BuildResult], str]] | None = None
_message: tuple[str, str] = ("", "")  # (text, icon) of the last result
_items_cache: list[tuple] = []  # Blender needs a Python reference to enum items
_items_key: tuple = ()


def _export_root(character) -> str:
    return bpy.path.abspath(armour_ops.export_root(character))


def _gender(character) -> str:
    return clips.gender_of(character.build)


def _catalogue(character) -> clips.Catalogue | None:
    """The character's clip catalogue; None when the export root has none (raises on a bad file)."""
    gender = _gender(character)
    if not gender or not clips.catalogue_path(_export_root(character), gender).is_file():
        return None
    return clips.load_catalogue(_export_root(character), gender)


def _redraw() -> None:
    for window in getattr(bpy.context.window_manager, "windows", []):
        for area in window.screen.areas:
            area.tag_redraw()


def _set_message(text: str, ok: bool) -> None:
    global _message
    _message = (text, "CHECKMARK" if ok else "ERROR")


def _tick() -> float | None:
    """Timer: show the running call; put its result in when it ends."""
    global _job
    if _job is None:
        return None
    job, on_success = _job
    result = job.poll()
    if result is None:
        progress.update(PROGRESS_KEY, job.elapsed, job.last_log_line, job.cancelling)
        return operators.POLL_SECONDS
    _job = None
    message, level = result.message, "INFO" if result.ok else "WARNING" if result.cancelled else "ERROR"
    if result.ok:
        try:
            message = on_success(result) or message
        except (clips.ClipError, clips_scene.ClipSceneError, OSError) as exc:
            message, level = str(exc), "ERROR"
    elif not result.cancelled:
        print(f"StarBreaker character clips failed: {result.message}\n{job.log}")
    _set_message(message, level == "INFO")
    progress.end(PROGRESS_KEY, message, level)
    _redraw()
    return None


def _start(character, clip_ids: list[str], label: str, on_success: Callable[[BuildResult], str]) -> str:
    """Start `character clips` for the character's gender; return "" or a plain message why not."""
    global _job
    if _job is not None:
        return "StarBreaker is writing poses and animations already."
    prefs = operators._prefs()
    try:
        program = find_program(operators._abspath(getattr(prefs, "starbreaker_program", "")))
        args = clips_arguments(program, _export_root(character), _gender(character),
                               data_p4k=operators._abspath(getattr(prefs, "data_p4k", "")), clips=clip_ids)
        _job = (CliJob.start(args, clips.parse_clips_result), on_success)
    except (ProgramNotFound, InvalidRequest) as exc:
        return str(exc)
    except OSError as exc:
        return f"The StarBreaker program could not start: {exc.strerror or exc}."
    progress.begin(PROGRESS_KEY, label, STARBREAKER_OT_character_clips_cancel.bl_idname)
    if not bpy.app.timers.is_registered(_tick):
        bpy.app.timers.register(_tick, first_interval=operators.POLL_SECONDS)
    return ""


def put_on(scene: bpy.types.Scene, path, mode: str, frame: int) -> str:
    """Put the clip asset at `path` on the scene's character (`mode` POSE at `frame`, or PLAY)."""
    character = state.get(scene)
    armature = armature_of(character.package_root)
    if armature is None:
        raise clips_scene.ClipSceneError("The character has no armature.")
    asset = clips.load_asset(path)
    if mode == POSE:
        if frame >= asset.frames:
            raise clips.ClipError(f"{asset.name} has frames 0 to {asset.frames - 1}.")
        posed, missing = clips_scene.apply_pose(armature, asset, clips.frame_time(asset.fps, frame))
        message = f"Posed {posed} bones at frame {frame}."
    else:
        posed, _, missing = clips_scene.play(scene, armature, asset)
        message = f"Playing on {posed} bones, scene frames {scene.frame_start} to {scene.frame_end}."
    if missing:
        message += f" {len(missing)} bones of the clip are not on the armature."
    return message


def _put_on_later(scene_name: str, clip_id: str, mode: str, frame: int) -> Callable[[BuildResult], str]:
    def done(result: BuildResult) -> str:
        from .panel import window_override  # the panel imports this module

        scene = bpy.data.scenes.get(scene_name)
        if scene is None:
            raise clips.ClipError(f"The scene {scene_name} no longer exists.")
        character = state.get(scene)
        relative = (result.data.get("clips") or {}).get(clip_id) or clips.asset_relative(clip_id)
        message = put_on(scene, Path(_export_root(character)) / relative, mode, frame)
        with bpy.context.temp_override(**window_override(bpy.context, scene)):
            bpy.ops.ed.undo_push(message="StarBreaker: game pose")
        return message

    return done


def _clip_items(self, context: bpy.types.Context | None) -> list[tuple]:
    global _items_cache, _items_key
    if context is None:
        return _items_cache
    character = state.get(context.scene)
    try:
        catalogue = _catalogue(character)
    except (clips.ClipError, ValueError):
        catalogue = None
    if catalogue is None:
        _items_cache, _items_key = [], ()
        return _items_cache
    if _items_key != (id(catalogue),):
        _items_cache = [
            (c.id, f"{c.label}  ({c.frames} frames)", c.id, "NONE", index)
            for index, c in enumerate(catalogue.playable())
        ]
        _items_key = (id(catalogue),)
    return _items_cache


class STARBREAKER_OT_character_clip_pick(bpy.types.Operator):
    """Choose a game pose or animation, with a search field"""

    bl_idname = "starbreaker.character_clip_pick"
    bl_label = "Choose a Clip"
    bl_options = {"INTERNAL"}
    bl_property = "clip"

    clip: EnumProperty(name="Clip", items=_clip_items)  # type: ignore[assignment]

    def invoke(self, context: bpy.types.Context, event: bpy.types.Event) -> set[str]:
        context.window_manager.invoke_search_popup(self)
        return {"RUNNING_MODAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        character = state.get(context.scene)
        character.pose_clip = self.clip
        character.pose_frame = 0
        return {"FINISHED"}


class STARBREAKER_OT_character_clips_load(bpy.types.Operator):
    """Ask StarBreaker for the list of the game's poses and animations of this character's gender"""

    bl_idname = "starbreaker.character_clips_load"
    bl_label = "Load Poses and Animations"
    bl_options = {"INTERNAL"}

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return _job is None

    def execute(self, context: bpy.types.Context) -> set[str]:
        message = _start(state.get(context.scene), [], LABELS[None], lambda result: "")
        if message:
            _set_message(message, False)
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        _redraw()
        return {"FINISHED"}


class STARBREAKER_OT_character_clip_apply(bpy.types.Operator):
    """Put the chosen clip on the character"""

    bl_idname = "starbreaker.character_clip_apply"
    bl_label = "Apply Clip"
    bl_options = {"REGISTER", "UNDO", "INTERNAL"}

    mode: EnumProperty(  # type: ignore[assignment]
        name="Mode",
        items=[(POSE, "Apply pose", "Set the pose of the chosen frame (no animation)"),
               (PLAY, "Play animation", "Make an action of the whole clip and set the scene's frame range to it")],
        default=POSE,
    )

    @classmethod
    def description(cls, context: bpy.types.Context, properties) -> str:
        if properties.mode == PLAY:
            return "Make an action of the whole clip on the character and set the scene's frame range to it"
        return "Set the character's pose to the chosen frame of the clip (no animation)"

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return _job is None and bool(state.get(context.scene).pose_clip)

    def execute(self, context: bpy.types.Context) -> set[str]:
        character = state.get(context.scene)
        clip_id, frame = character.pose_clip, character.pose_frame
        try:
            catalogue = _catalogue(character)
            clip = catalogue.clip(clip_id) if catalogue else None
            if clip is None:
                raise clips.ClipError("The chosen clip is not in the catalogue: choose it again.")
            if self.mode == POSE and frame >= clip.frames:
                raise clips.ClipError(f"{clip.name} has frames 0 to {clip.frames - 1}.")
            path = clips.asset_path(_export_root(character), clip_id)
            if path.is_file():
                message = put_on(context.scene, path, self.mode, frame)
                _set_message(message, True)
                self.report({"INFO"}, message)
                return {"FINISHED"}
        except (clips.ClipError, clips_scene.ClipSceneError, OSError) as exc:
            _set_message(str(exc), False)
            self.report({"ERROR"}, str(exc))
            return {"CANCELLED"}
        message = _start(character, [clip_id], LABELS[self.mode],
                         _put_on_later(context.scene.name, clip_id, self.mode, frame))
        if message:
            _set_message(message, False)
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        _redraw()
        return {"FINISHED"}


class STARBREAKER_OT_character_rest_pose(bpy.types.Operator):
    """Take the game pose or animation off the character (the body sliders stay)"""

    bl_idname = "starbreaker.character_rest_pose"
    bl_label = "Rest Pose"
    bl_options = {"REGISTER", "UNDO", "INTERNAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        armature = armature_of(state.get(context.scene).package_root)
        if armature is None:
            self.report({"ERROR"}, "The character has no armature.")
            return {"CANCELLED"}
        reset = clips_scene.rest_pose(armature)
        _set_message(f"Rest pose: {reset} bones reset.", True)
        return {"FINISHED"}


class STARBREAKER_OT_character_clips_cancel(bpy.types.Operator):
    """Stop writing the poses and animations"""

    bl_idname = "starbreaker.character_clips_cancel"
    bl_label = "Cancel"
    bl_options = {"INTERNAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        if _job is not None:
            _job[0].cancel()
        return {"FINISHED"}


def _status(layout: bpy.types.UILayout) -> None:
    if _job is not None:
        layout.label(text="StarBreaker is writing ...", icon="SORTTIME")
    elif _message[0]:
        layout.label(text=_message[0], icon=_message[1])


def draw_poses(layout: bpy.types.UILayout, context: bpy.types.Context, character) -> None:
    if not _gender(character):
        layout.label(text="The character's build record names no gender.", icon="ERROR")
        return
    try:
        catalogue = _catalogue(character)
    except (clips.ClipError, ValueError) as exc:
        layout.label(text=str(exc), icon="ERROR")
        catalogue = None
    if catalogue is None:
        layout.operator(STARBREAKER_OT_character_clips_load.bl_idname, text="Load poses and animations", icon="IMPORT")
        _status(layout)
        return
    clip = catalogue.clip(character.pose_clip)
    column = layout.column(align=True)
    playable = len(catalogue.playable())
    left_out = len(catalogue.clips) - playable
    column.label(text=f"Clip ({playable} to choose from)")
    column.operator(
        STARBREAKER_OT_character_clip_pick.bl_idname,
        text=clip.label if clip else "Choose a clip ...",
        icon="ACTION" if clip else "VIEWZOOM",
    )
    if clip is not None:
        info = column.row()
        info.enabled = False
        info.label(text=f"{clip.frames / clip.fps:.1f} s: {clip.frames} frames at {clip.fps:g} fps")
        frame = layout.split(factor=0.6, align=True)
        frame.prop(character, "pose_frame", text="Frame")
        frame.label(text=f"0 to {clip.frames - 1}")
    buttons = layout.column(align=True)
    row = buttons.row(align=True)
    row.operator(STARBREAKER_OT_character_clip_apply.bl_idname, text="Apply pose", icon="POSE_HLT").mode = POSE
    row.operator(STARBREAKER_OT_character_clip_apply.bl_idname, text="Play animation", icon="PLAY").mode = PLAY
    buttons.operator(STARBREAKER_OT_character_rest_pose.bl_idname, text="Rest pose", icon="ARMATURE_DATA")
    if left_out:
        note = layout.row()
        note.enabled = False
        note.label(text=f"{left_out} additive clips left out (they need a base pose)")
    _status(layout)


CLASSES = (
    STARBREAKER_OT_character_clip_pick,
    STARBREAKER_OT_character_clips_load,
    STARBREAKER_OT_character_clip_apply,
    STARBREAKER_OT_character_rest_pose,
    STARBREAKER_OT_character_clips_cancel,
)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    global _job
    if _job is not None:
        _job[0].cancel()
        _job = None
        progress.end(PROGRESS_KEY, "")
    if bpy.app.timers.is_registered(_tick):
        bpy.app.timers.unregister(_tick)
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
