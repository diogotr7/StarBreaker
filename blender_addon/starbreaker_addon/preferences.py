"""The add-on preferences (Preferences > Add-ons > StarBreaker).

`STARBREAKER_AP_preferences`: the post-open material refresh, and the link to
the `starbreaker` program that the character builder starts
(`character/cli_command.py`): the program path and an optional `Data.p4k`
(empty: the program's own search).
"""

from __future__ import annotations

import bpy
from bpy.props import BoolProperty, StringProperty


class STARBREAKER_AP_preferences(bpy.types.AddonPreferences):
    """User-configurable behaviour of the StarBreaker add-on."""

    bl_idname = __package__

    auto_refresh_unloaded_materials_on_load: BoolProperty(  # type: ignore[assignment]
        name="Refresh unloaded materials after file load",
        description=(
            "Automatically rebuild package materials after opening a generated "
            ".blend file when placeholder or unloaded material slots still need refresh."
        ),
        default=True,
    )
    starbreaker_program: StringProperty(  # type: ignore[assignment]
        name="StarBreaker program",
        description=(
            "The starbreaker program (starbreaker.exe on Windows) that exports "
            "characters. Empty: search the system PATH."
        ),
        subtype="FILE_PATH",
        default="",
    )
    data_p4k: StringProperty(  # type: ignore[assignment]
        name="Data.p4k",
        description=(
            "The game's Data.p4k. Empty: the program finds the installed game itself."
        ),
        subtype="FILE_PATH",
        default="",
    )

    def draw(self, context: bpy.types.Context) -> None:
        layout = self.layout
        layout.label(text="Post-open behaviour:")
        layout.prop(self, "auto_refresh_unloaded_materials_on_load")
        layout.label(text="Character builder:")
        layout.prop(self, "starbreaker_program")
        layout.prop(self, "data_p4k")
