"""The "Character Builder" panel and its section 1 (plan WOR-1431, section 4).

`STARBREAKER_PT_character_builder` (3D view, StarBreaker tab) draws six
sections as in-layout panels (`layout.panel_prop`) whose open state is stored
in `state.StarBreakerCharacterState`, so it is saved in the `.blend`. With no
character in the scene only section 1 opens; the others are grey, under one
line that says why.
Section 2: the face colours and amounts (`face_panel.py`, WOR-1670).
Section 3: the body sliders (`body_shape_ops.py`, WOR-1673).
Sections 4 and 5: the slot map (`slot_map.py`), with a header switch for the
hotspots on the model (`hotspots.py`). Section 6: the game's poses and
animations (`clips_ops.py`, WOR-2076). Section 1: "New male" / "New female" (`STARBREAKER_OT_character_new`, the
game's default file), "Load .chf" (`STARBREAKER_OT_character_load_chf`), the
export folder, the face choice set with its size line (`choices_export.py`,
WOR-1671), the source line and the progress line (`operators.draw_job_status`).
`apply_result` puts a finished build into the scene that started it and makes
one undo step; `put_in_scene` is its part that `export_again.py` uses too.
"""

from __future__ import annotations

import contextlib
import json
from typing import Callable, Iterator

import bpy
from bpy.props import EnumProperty, StringProperty

from . import (
    armour,
    armour_ops,
    armour_scene,
    body_shape_ops,
    choices_export,
    clips_ops,
    face_panel,
    operators,
    picture,
    scene_import,
    slot_map,
    source,
    state,
)
from .cli_command import GENDERS
from .cli_result import BuildResult

NEED_CHARACTER = "Make or load a character first"


@contextlib.contextmanager
def work_in(context: bpy.types.Context, scene: bpy.types.Scene) -> Iterator[None]:
    """Context for work on `scene` in a timer: with a window that shows it, else with any window, which keeps its scene.

    Two overrides: Blender ignores the `scene` of one that also has a `window`. The context would have the scene of the
    window with the view layer of `scene`, and an update of that pair crashes (Blender 5.3.1, WOR-4575)."""
    windows = list(getattr(context.window_manager, "windows", []))
    window = next((w for w in windows if w.scene == scene), windows[0] if windows else None)
    layer = window.view_layer if window is not None and window.scene == scene else scene.view_layers[0]
    with context.temp_override(window=window) if window is not None else contextlib.nullcontext():
        with context.temp_override(scene=scene, view_layer=layer):
            yield


def put_in_scene(
    scene: bpy.types.Scene, result: BuildResult, replace: bpy.types.Object | None,
    before_replace: Callable[[bpy.types.Object], None] | None = None,
) -> bpy.types.Object:
    """The character of `result` in place of `replace`, with its outfit; its package root. The builder takes it,
    except when it holds another character of the scene."""
    data = result.data
    if not data.get("export_root") or not result.scene:
        raise scene_import.CharacterImportError("StarBreaker gave a result with no export folder or no scene.")
    character = state.get(scene)
    in_builder = character.package_root in (None, replace)
    # A linked copy of the scene has the same character in its builder.
    copies = [state.get(other) for other in bpy.data.scenes
              if replace is not None and other != scene and state.get(other).package_root == replace]
    root = scene_import.import_character(
        bpy.context, scene, data["export_root"], result.scene, replace=replace, before_replace=before_replace
    )
    if in_builder:
        character.package_root = root
    for other in copies:
        other.package_root = root
    # Hide the covered zones and objects; a package made before in another
    # outfit takes the result's outfit (WOR-1444).
    armour_scene.apply_outfit(bpy.context, root, data.get("outfit"))
    if not in_builder:
        return root
    character.build_json = json.dumps(data.get("build"))
    # The slot rows of section 4 (WOR-1444) and the port rows of section 5
    # (WOR-1447): the result's wear and carry ports and the export root's
    # catalogue. A new character never keeps the old rows.
    catalogue = armour.load_catalogue(data["export_root"])
    anchors = armour_scene.slot_anchors(root, data.get("outfit"))
    character.outfit_json = json.dumps(armour_ops.outfit_block(data, catalogue, anchors))
    picture.render_later(scene.name)
    return root


def apply_result(scene_name: str, result: BuildResult) -> str:
    """Put the character of `result` into its scene, as one undo step."""
    context = bpy.context
    scene = bpy.data.scenes.get(scene_name)
    if scene is None:
        raise scene_import.CharacterImportError(f"The scene {scene_name} no longer exists.")
    character = state.get(scene)
    with work_in(context, scene):
        put_in_scene(scene, result, character.package_root)
        # A timer makes no undo step of its own (plan 4.2).
        bpy.ops.ed.undo_push(message="StarBreaker: add character")
    return f"Added {result.data.get('package', '')} to the scene."


def _start(context: bpy.types.Context, *, chf: str = "", gender: str = "") -> str:
    character = state.get(context.scene)
    scene_name = context.scene.name
    choice_set, styles = choices_export.choice_request(character)
    # `outfit=True` (WOR-2365): a reused package keeps the outfit it was first
    # made with in its scene.json; with no outfit request the result has no
    # outfit block and only the body slots, so the scene kept an old undersuit
    # that the Armour section could not show. Ask for the file's own outfit.
    return operators.start_build(
        character.export_root,
        source.package_name(chf=chf, gender=gender),
        chf=chf,
        gender=gender,
        outfit=True,
        choices=choice_set,
        styles=styles,
        on_success=lambda result: apply_result(scene_name, result),
    )


class STARBREAKER_OT_character_new(bpy.types.Operator):
    """Make a character from the game's default file of this gender"""

    bl_idname = "starbreaker.character_new"
    bl_label = "New Character"
    bl_options = {"INTERNAL"}

    gender: EnumProperty(  # type: ignore[assignment]
        name="Gender", items=[(g, g.title(), "") for g in GENDERS]
    )

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return not operators.job_running()

    def execute(self, context: bpy.types.Context) -> set[str]:
        message = _start(context, gender=self.gender)
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


class STARBREAKER_OT_character_load_chf(bpy.types.Operator):
    """Make a character from a saved character file (.chf)"""

    bl_idname = "starbreaker.character_load_chf"
    bl_label = "Load .chf"
    bl_options = {"INTERNAL"}

    filepath: StringProperty(subtype="FILE_PATH")  # type: ignore[assignment]
    filter_glob: StringProperty(default="*.chf", options={"HIDDEN"})  # type: ignore[assignment]

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return not operators.job_running()

    def invoke(self, context: bpy.types.Context, event: bpy.types.Event) -> set[str]:
        context.window_manager.fileselect_add(self)
        return {"RUNNING_MODAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        message = _start(context, chf=bpy.path.abspath(self.filepath))
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


def _draw_character(layout: bpy.types.UILayout, context: bpy.types.Context, character) -> None:
    buttons = layout.column(align=True)
    buttons.scale_y = 1.0 if character.package_root else 1.6
    new = buttons.row(align=True)
    new.operator(STARBREAKER_OT_character_new.bl_idname, text="New male", icon="USER").gender = "male"
    new.operator(STARBREAKER_OT_character_new.bl_idname, text="New female", icon="USER").gender = "female"
    buttons.operator(STARBREAKER_OT_character_load_chf.bl_idname, text="Load .chf ...", icon="FILEBROWSER")
    folder = layout.column(align=True)
    folder.label(text="Export folder:")
    folder.prop(character, "export_root", text="")
    choices_export.draw_choices(layout, character)
    line = source.source_line(character.build) if character.package_root else ""
    if line:
        layout.label(text=line, icon="FILE")
    operators.draw_job_status(layout, context)


# (stored open-state property, title, icon, body)
SECTIONS = (
    ("show_character", "1  Character", "ARMATURE_DATA", _draw_character),
    ("show_face", "2  Face", "USER", face_panel.draw_face),
    ("show_body", "3  Body", "OUTLINER_OB_ARMATURE", body_shape_ops.draw_body),
    ("show_armour", "4  Armour and clothes", "MOD_CLOTH", slot_map.draw_slots),
    ("show_gear", "5  Weapons and gear", "TOOL_SETTINGS", slot_map.draw_ports),
    ("show_pose", "6  Pose and animation", "POSE_HLT", clips_ops.draw_poses),
)
#: The sections with buttons that are off for a character of an old export.
ITEM_SECTIONS = ("show_face", "show_armour", "show_gear")
# Section header switches: the hotspots on the model (`hotspots.py`).
HEADER_SWITCHES = {"show_face": "show_face_hotspots", "show_armour": "show_slot_hotspots", "show_gear": "show_port_hotspots"}


class STARBREAKER_PT_character_builder(bpy.types.Panel):
    bl_label = "Character Builder"
    bl_idname = "STARBREAKER_PT_character_builder"
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "StarBreaker"

    def draw(self, context: bpy.types.Context) -> None:
        from ..old_export_ui import draw_message
        from ..runtime.old_export import refusal

        character = state.get(context.scene)
        has_character = character.package_root is not None
        for index, (prop, title, icon, body_draw) in enumerate(SECTIONS):
            if index and not has_character:
                if index == 1:
                    self.layout.label(text=NEED_CHARACTER, icon="INFO")
                row = self.layout.row()
                row.enabled = False
                row.label(text=title, icon=icon)
                continue
            header, body = self.layout.panel_prop(character, prop)
            header.label(text=title, icon=icon)
            if prop in HEADER_SWITCHES:
                slot_map.draw_hotspot_switch(header, character, HEADER_SWITCHES[prop])
            if body is not None:
                if prop in ITEM_SECTIONS and (message := refusal(character.package_root)):
                    draw_message(body, context, message)
                body_draw(body, context, character)


CLASSES = (STARBREAKER_OT_character_new, STARBREAKER_OT_character_load_chf, STARBREAKER_PT_character_builder)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
