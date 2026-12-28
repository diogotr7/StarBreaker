"""Section 2 face choices: the rows, the search pop-up and the clear button (WOR-1671).

One row per choice slot (`choices.Slot`): its label, a full-width button with
the chosen option (click: a search pop-up of the slot's options by label,
`STARBREAKER_OT_character_choice`, as the slot rows of the WOR-1511 design) and
a clear button (`STARBREAKER_OT_character_choice_clear`) when the slot offers
"none" and something is chosen. An option the package does not hold has the
download mark; choosing it says how to export it and changes nothing. Each
change is one undo step (`choices_scene.choose`, then `ed.undo_push`).
"""

from __future__ import annotations

import bpy
from bpy.props import EnumProperty, StringProperty

from . import choices, choices_scene, operators, state
from .choices import Slot

PREFIX = "o:"  # enum identifiers: an option id may be "" (the "none" option)
_items_cache: list[tuple] = []  # Blender needs a Python reference to enum items


def _slot(context: bpy.types.Context, slot_id: str) -> tuple[bpy.types.Object | None, Slot | None, dict]:
    root = state.get(context.scene).package_root
    block, chosen = choices_scene.character_choices(root)
    return root, (block.slot(slot_id) if block is not None else None), chosen


def _option_items(self, context: bpy.types.Context | None) -> list[tuple]:
    global _items_cache
    if context is None:
        return _items_cache
    _, slot, chosen = _slot(context, self.slot)
    items = []
    for index, option in enumerate(slot.options if slot is not None else ()):
        if option.exported:
            icon = "CHECKMARK" if chosen.get(slot.id) == option.id else "NONE"
            tip = option.id or "No style"
        else:
            icon, tip = "IMPORT", choices.not_exported_message(slot, option)
        items.append((PREFIX + option.id, option.title, tip, icon, index))
    _items_cache = items
    return _items_cache


def _choose(operator: bpy.types.Operator, context: bpy.types.Context, slot_id: str, option_id: str) -> set[str]:
    root, slot, _ = _slot(context, slot_id)
    if root is None or slot is None:
        operator.report({"ERROR"}, "The character has no such choice: export it again.")
        return {"CANCELLED"}
    option = slot.option(option_id)
    if option is not None and not option.exported:
        operator.report({"INFO"}, choices.not_exported_message(slot, option))
        return {"CANCELLED"}
    try:
        message = choices_scene.choose(context, root, slot_id, option_id)
    except choices_scene.ChoiceError as exc:
        operator.report({"ERROR"}, str(exc))
        return {"CANCELLED"}
    bpy.ops.ed.undo_push(message=f"StarBreaker: {message}")
    return {"FINISHED"}


class STARBREAKER_OT_character_choice(bpy.types.Operator):
    """Choose a style or pattern for this part of the face"""

    bl_idname = "starbreaker.character_choice"
    bl_label = "Choose"
    bl_options = {"REGISTER", "INTERNAL"}  # one undo step, made by `_choose`
    bl_property = "choice"

    slot: StringProperty(options={"HIDDEN"})  # type: ignore[assignment]
    choice: EnumProperty(name="Choice", items=_option_items)  # type: ignore[assignment]

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return operators.is_current_export(cls, context)

    def invoke(self, context: bpy.types.Context, event: bpy.types.Event) -> set[str]:
        context.window_manager.invoke_search_popup(self)
        return {"RUNNING_MODAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        return _choose(self, context, self.slot, self.choice[len(PREFIX):])


class STARBREAKER_OT_character_choice_clear(bpy.types.Operator):
    """Take this style or pattern away"""

    bl_idname = "starbreaker.character_choice_clear"
    bl_label = "Clear"
    bl_options = {"REGISTER", "INTERNAL"}

    slot: StringProperty(options={"HIDDEN"})  # type: ignore[assignment]

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return operators.is_current_export(cls, context)

    def execute(self, context: bpy.types.Context) -> set[str]:
        _, slot, _ = _slot(context, self.slot)
        if slot is None or not slot.allows_none:
            self.report({"ERROR"}, "This part of the face cannot be empty.")
            return {"CANCELLED"}
        return _choose(self, context, self.slot, "")


def draw_choice(layout: bpy.types.UILayout, slot: Slot, chosen: dict[str, str]) -> None:
    """One row: the label, the chosen option (a search pop-up) and ✕ when "none" is offered."""
    option = slot.option(chosen.get(slot.id, slot.current))
    column = layout.column(align=True)
    column.label(text=slot.title)
    line = column.row(align=True)
    empty = option is None or option.id == ""
    line.active = not empty  # dimmed when empty, still clickable
    pick = line.operator(STARBREAKER_OT_character_choice.bl_idname,
                         text=option.title if option is not None else choices.NONE_LABEL,
                         icon="ADD" if empty else "CHECKMARK")
    pick.slot = slot.id
    if slot.allows_none and not empty:
        line.operator(STARBREAKER_OT_character_choice_clear.bl_idname, text="", icon="X").slot = slot.id


CLASSES = (STARBREAKER_OT_character_choice, STARBREAKER_OT_character_choice_clear)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
