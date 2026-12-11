"""The character builder's state, saved in the `.blend` (`Scene.starbreaker_character`).

`StarBreakerCharacterState`: the character in the scene (its package root
object), the export folder, the build record of the last import (JSON), and
the open or closed state of each of the five panel sections (plan WOR-1431,
section 4.1), the outfit block (`outfit.Outfit`, WOR-1511), the switches of
the hotspots on the model (`hotspots.py`) and the category that section 4
shows (`slot_category`: Armour or Clothes, WOR-1509).
"""

from __future__ import annotations

import json

import bpy
from bpy.props import BoolProperty, EnumProperty, PointerProperty, StringProperty

from .armour import ARMOUR, CLOTHES

SCENE_PROP = "starbreaker_character"


class StarBreakerCharacterState(bpy.types.PropertyGroup):
    package_root: PointerProperty(  # type: ignore[assignment]
        name="Character", type=bpy.types.Object,
        description="The package root object of the character in this scene",
    )
    export_root: StringProperty(  # type: ignore[assignment]
        name="Export folder", subtype="DIR_PATH",
        description="The StarBreaker export folder: the character and its shared Data files go here",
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
    show_slot_hotspots: BoolProperty(  # type: ignore[assignment]
        name="Outfit hotspots", default=False,
        description="Show a button on the character for each armour or clothes slot: click it to choose a piece",
    )
    show_port_hotspots: BoolProperty(  # type: ignore[assignment]
        name="Gear hotspots", default=False,
        description="Show a button on the character for each item port: click it to choose an item",
    )
    show_character: BoolProperty(name="Character", default=True)  # type: ignore[assignment]
    show_face: BoolProperty(name="Face", default=False)  # type: ignore[assignment]
    show_body: BoolProperty(name="Body", default=False)  # type: ignore[assignment]
    show_armour: BoolProperty(name="Armour", default=False)  # type: ignore[assignment]
    show_gear: BoolProperty(name="Weapons and gear", default=False)  # type: ignore[assignment]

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
