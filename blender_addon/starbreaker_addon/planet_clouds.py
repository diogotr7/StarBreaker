"""The cloud time of a planet scene: panel rows and the buttons that move it (WOR-4977).

The value is the custom property ``cloud_time`` (seconds, 0 at the start of the game) on the object
``<body> Clouds``. The exporter writes it and the material of the clouds in ``scene.blend`` reads it, so it
works, and keeps its keyframes, with no add-on. This module only shows and sets it. The speed comes from
``planet.clouds.wind`` in the ``scene.json`` beside the open file ("Cloud time" in
``docs/decomposed-export-contract.md``).
"""

from __future__ import annotations

from functools import lru_cache
import json
from pathlib import Path

import bpy
from bpy.props import BoolProperty, FloatProperty, StringProperty
from bpy.types import Operator

CLOUD_TIME = "cloud_time"
CLOUD_TIME_PATH = f'["{CLOUD_TIME}"]'
#: The exporter names the object of the clouds ``<body> Clouds``.
CLOUDS_SUFFIX = " Clouds"

_MINUTE = 60
_HOUR = 60 * _MINUTE
_DAY = 24 * _HOUR
#: Label and seconds of the buttons.
STEPS = (("-1 d", -_DAY), ("-1 h", -_HOUR), ("+1 h", _HOUR), ("+1 d", _DAY))


@lru_cache(maxsize=1)
def _read_planet(path: Path, _modified: int) -> dict | None:
    planet = json.loads(path.read_text(encoding="utf-8")).get("planet")
    return planet if isinstance(planet, dict) else None


def load_planet(blend_path: str) -> dict | None:
    """The record ``planet`` of the package of this ``.blend``. ``None``: it is not in a planet package."""
    if not blend_path:
        return None
    path = Path(blend_path).with_name("scene.json")
    try:
        return _read_planet(path, path.stat().st_mtime_ns)
    except (OSError, ValueError):  # moved out of its package, or not a JSON file: the time still works
        return None


def duration_text(seconds: float) -> str:
    """``-1 d 02:03:04``."""
    days, rest = divmod(round(abs(seconds)), _DAY)
    hours, rest = divmod(rest, _HOUR)
    clock = f"{hours:02}:{rest // _MINUTE:02}:{rest % _MINUTE:02}"
    return ("-" if seconds < 0 else "") + (f"{days} d {clock}" if days else clock)


def info_lines(seconds: float, wind: dict | None) -> list[str]:
    """What the cloud time means. ``wind`` is ``clouds.wind`` of the body, if its package is known."""
    lines = [f"Time: {duration_text(seconds)}"]
    if wind:
        speed = abs(wind["turns_per_second"])
        lines.append(f"Moved: {abs(seconds) * speed * 360:.2f}° around the planet")
        lines.append(f"Full turn: {1 / speed / _DAY:.1f} days")
    return lines


def missing_time_line(clouds: dict) -> str:
    """Why the clouds have no cloud time, short enough for a sidebar of the normal width. A package from before the cloud time has no ``wind``."""
    moves = clouds["wind"] is not None if "wind" in clouds else clouds["changes_in_game"]
    return "Export again to move them" if moves else "Do not change in the game"


class STARBREAKER_OT_move_clouds(Operator):
    bl_idname = "starbreaker.move_clouds"
    bl_label = "Move Clouds"
    bl_description = "Move the clouds in time, as the wind of the game does"
    bl_options = {"REGISTER", "UNDO"}

    object_name: StringProperty(options={"HIDDEN"})
    seconds: FloatProperty(name="Seconds", description="Added to the cloud time")
    reset: BoolProperty(name="From the Start", description="Count from 0, the start of the game")

    def execute(self, context):
        clouds = context.scene.objects.get(self.object_name)
        if clouds is None or CLOUD_TIME not in clouds:
            self.report({"ERROR"}, f"{self.object_name} has no cloud time")
            return {"CANCELLED"}
        start = 0.0 if self.reset else clouds[CLOUD_TIME]
        clouds[CLOUD_TIME] = float(start + self.seconds)
        clouds.update_tag()  # a custom property set by Python does not run the drivers that read it
        if context.scene.tool_settings.use_keyframe_insert_auto:  # as for a field that the user edits
            clouds.keyframe_insert(CLOUD_TIME_PATH)
        return {"FINISHED"}


def draw(layout, context) -> bool:
    """The rows for each planet with clouds in the scene. ``False``: there is none."""
    shells = [obj for obj in context.scene.objects if CLOUD_TIME in obj or obj.name.endswith(CLOUDS_SUFFIX)]
    if not shells:
        return False
    planet = load_planet(bpy.data.filepath) or {}
    record = planet.get("clouds")
    drawn = False
    for clouds in shells:
        exported = clouds.name == f"{planet.get('id')}{CLOUDS_SUFFIX}" and record is not None
        if CLOUD_TIME in clouds:
            _draw_time(layout.box(), clouds, record.get("wind") if exported else None)
        elif exported:
            box = layout.box()
            box.label(text=clouds.name, icon="INFO")
            box.label(text=missing_time_line(record))
        else:
            continue  # an object of the user with such a name
        drawn = True
    return drawn


def _draw_time(box, clouds, wind: dict | None) -> None:
    box.enabled = clouds.is_editable  # not for a linked planet
    box.label(text=clouds.name)
    field = box.row(align=True)
    field.prop(clouds, CLOUD_TIME_PATH, text="Cloud Time (s)")
    field.prop_decorator(clouds, CLOUD_TIME_PATH)  # the keyframe button
    steps = box.row(align=True)
    for text, seconds in STEPS:
        move = steps.operator(STARBREAKER_OT_move_clouds.bl_idname, text=text)
        move.object_name, move.seconds, move.reset = clouds.name, seconds, False
    reset = steps.operator(STARBREAKER_OT_move_clouds.bl_idname, text="", icon="LOOP_BACK")
    reset.object_name, reset.seconds, reset.reset = clouds.name, 0.0, True
    for line in info_lines(clouds[CLOUD_TIME], wind):
        box.label(text=line)


def register() -> None:
    bpy.utils.register_class(STARBREAKER_OT_move_clouds)


def unregister() -> None:
    bpy.utils.unregister_class(STARBREAKER_OT_move_clouds)
