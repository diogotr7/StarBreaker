"""The character builder's state, saved in the `.blend` (`Scene.starbreaker_character`).

`StarBreakerCharacterState`: the character in the scene (its package root
object), the export folder (a scene with none shows the last one set, from
`last_folder`, WOR-2044), the build record of the last import (JSON), and
the open or closed state of each of the six panel sections (plan WOR-1431,
section 4.1), the outfit block (`outfit.Outfit`, WOR-1511), the switches of
the hotspots on the model (`hotspots.py`) and the category that section 4
shows (`slot_category`: Armour or Clothes, WOR-1509), and the face choice set
of an export (`choice_set`, `choice_styles`: `choices_export.py`, WOR-1671), and the
switch of the face part hotspots (`show_face_hotspots`, `face_hotspots.py`, WOR-1672),
and the chosen game clip and frame of section 6 (`pose_clip`, `pose_frame`, `clips_ops.py`, WOR-2076).
"""

from __future__ import annotations

import json

import bpy
from bpy.props import BoolProperty, EnumProperty, IntProperty, PointerProperty, StringProperty

from . import last_folder
from .armour import ARMOUR, CLOTHES

SCENE_PROP = "starbreaker_character"


_remembered: str | None = None  # `last_folder` read once per session


def _config_dir() -> str:
    return bpy.utils.user_resource("CONFIG", path="starbreaker")


def _get_export_root(self) -> str:
    """The scene's folder, or with none the folder set last in any file (WOR-2044)."""
    global _remembered
    own = self.get("export_root")
    if own:
        return own
    if _remembered is None:
        _remembered = last_folder.read(_config_dir())
    return _remembered


def _set_export_root(self, value: str) -> None:
    global _remembered
    self["export_root"] = value
    if value:
        # Absolute: a `//` path is relative to this file only.
        _remembered = bpy.path.abspath(value)
        last_folder.write(_config_dir(), _remembered)


def _choices_changed(self, context: bpy.types.Context) -> None:
    from . import choices_export  # the estimate job is bpy work, outside the import of the state

    choices_export.request_estimate(context)


class StarBreakerCharacterState(bpy.types.PropertyGroup):
    package_root: PointerProperty(  # type: ignore[assignment]
        name="Character", type=bpy.types.Object,
        description="The package root object of the character in this scene",
    )
    export_root: StringProperty(  # type: ignore[assignment]
        name="Export folder", subtype="DIR_PATH",
        description="The StarBreaker export folder: the character and its shared Data files go here",
        get=_get_export_root, set=_set_export_root,
    )
    build_json: StringProperty(  # type: ignore[assignment]
        name="Build record", description="The build record of the character (JSON)",
    )
    outfit_json: StringProperty(  # type: ignore[assignment]
        name="Outfit", description="The slots and ports of the outfit and what is on them (JSON)",
    )
    slot_category: EnumProperty(  # type: ignore[assignment]
        name="Slots",
        items=[
            (ARMOUR, "Armour", "Show the armour slots"),
            (CLOTHES, "Clothes", "Show the clothes slots. An undersuit hides them, but head wear"),
        ],
        default=ARMOUR,
        description="The slots that section 4, the outfit map and the hotspots show",
    )
    choice_set: EnumProperty(  # type: ignore[assignment]
        name="Face choices",
        items=[("file", "From the file", "Only the styles and patterns of the character file"),
               ("selected", "Selected styles", "The file's and the option ids listed below (comma-separated)"),
               ("all", "All for this sex", "Every style and pattern of the character's sex: a large export")],
        default="file", update=_choices_changed,
        description="The hair, beard and brow styles and the makeup and tattoo patterns the export holds",
    )
    choice_styles: StringProperty(  # type: ignore[assignment]
        name="Styles", update=_choices_changed,
        description="Option ids for Selected styles, comma-separated (hair_33, makeup_lips_02)",
    )
    show_slot_hotspots: BoolProperty(  # type: ignore[assignment]
        name="Outfit hotspots", default=False,
        description="Show a button on the character for each armour or clothes slot: click it to choose a piece",
    )
    show_port_hotspots: BoolProperty(  # type: ignore[assignment]
        name="Gear hotspots", default=False,
        description="Show a button on the character for each item port: click it to choose an item",
    )
    show_face_hotspots: BoolProperty(  # type: ignore[assignment]
        name="Face hotspots", default=False,
        description="Show a button on each face part: click it to change its shape",
    )
    pose_clip: StringProperty(  # type: ignore[assignment]
        name="Clip", description="The id of the game pose or animation chosen in section 6",
    )
    pose_frame: IntProperty(  # type: ignore[assignment]
        name="Frame", default=0, min=0,
        description="The frame of the clip that Apply pose sets (0 is the first)",
    )
    show_character: BoolProperty(name="Character", default=True)  # type: ignore[assignment]
    show_face: BoolProperty(name="Face", default=False)  # type: ignore[assignment]
    show_body: BoolProperty(name="Body", default=False)  # type: ignore[assignment]
    show_armour: BoolProperty(name="Armour", default=False)  # type: ignore[assignment]
    show_gear: BoolProperty(name="Weapons and gear", default=False)  # type: ignore[assignment]
    show_pose: BoolProperty(name="Pose and animation", default=False)  # type: ignore[assignment]

    @property
    def build(self) -> dict | None:
        try:
            value = json.loads(self.build_json) if self.build_json else None
        except ValueError:
            return None
        return value if isinstance(value, dict) else None


def get(scene: bpy.types.Scene) -> StarBreakerCharacterState:
    return getattr(scene, SCENE_PROP)


def register() -> None:
    bpy.utils.register_class(StarBreakerCharacterState)
    setattr(bpy.types.Scene, SCENE_PROP, PointerProperty(type=StarBreakerCharacterState))


def unregister() -> None:
    if hasattr(bpy.types.Scene, SCENE_PROP):
        delattr(bpy.types.Scene, SCENE_PROP)
    bpy.utils.unregister_class(StarBreakerCharacterState)
