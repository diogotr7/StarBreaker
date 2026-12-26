"""Sections 4 (Armour and clothes) and 5 (Weapons and gear) of the panel: the slot map (WOR-1511).

`draw_slots` draws one row for each slot, ordered from the top of the body down
by the height of the slot's anchor bone. A wide sidebar gets the slot map: three
columns, rows left and right of the picture of the character (`picture.py`), so
each row sits near its body part. A narrow sidebar (the default width) gets
full-width rows, so no name is cut, and an "Outfit map" button that opens the
same map in a wide pop-up (`STARBREAKER_PT_character_outfit_map`). `draw_ports` draws the item ports grouped by the piece that owns them.
A row: its label, one button with the worn piece (click: search pop-up,
`STARBREAKER_OT_character_pick`) and a clear button
(`STARBREAKER_OT_character_clear`). An empty row is dimmed; a row that cannot
be used is grey with its reason. The same operators serve the hotspots on the
model (`hotspots.py`).

Section 4 (WOR-1444) shows the slots of one category, Armour or Clothes, with a
switch (`slot_category`, WOR-1509); the outfit map and the hotspots follow it.
The "Set" search is for armour. A clothes slot that a worn item hides (an
undersuit hides all but head wear; a helmet hides the hat) is grey with
"Hidden by <item>". The choices of a slot are the catalogue's pieces of its
types for the character's gender (`armour`); a pick or a clear asks
StarBreaker for the new outfit (`armour_ops.request_outfit`), except a clear
that changes nothing else while no call runs, done in the scene at once
(`armour_ops.take_off`, WOR-1917). The other rows
stay usable while calls run (WOR-1918): the rows show the desired outfit
(`armour_ops.view_block`), and a row whose choice is still on its way has the
clock icon (`armour_ops.pending_ports`). A piece whose mesh
is not in the export root yet has the import icon and says so in its tooltip
(`armour.not_exported`, WOR-1596): a pick of it starts a longer export.

Section 5 (WOR-1447) shows the carry ports of the outfit (`gear.port_block`),
grouped by the piece that owns them. The choices of a port are the items of the
item catalogue that fit it (`gear.fits`); a pick asks StarBreaker for the
outfit with the new `--attach` list, a clear takes the item off at once when
it can (as in section 4). "Fill magazines for my weapons"
(`STARBREAKER_OT_character_fill_magazines`) puts the default loadout parts of
the carried items on the free ports that take them. The items that the last
outfit change could not keep are listed under the rows, with the cause.
"""

from __future__ import annotations

import json

import bpy
from bpy.props import EnumProperty, StringProperty

from . import armour, armour_ops, gear, operators, outfit, outfit_calls, picture, state

# Sidebar width, in UI units, from which the slot map uses three columns.
THREE_COLUMN_UNITS = 22
_items_cache: list[tuple] = []  # Blender needs a Python reference to enum items
NOT_EXPORTED = "Not exported yet: choosing it starts an export"


def _outfit(context: bpy.types.Context) -> outfit.Outfit:
    return outfit.Outfit(armour_ops.view_block(context.scene))


def _choice_name(key: str | None) -> str:
    return next((item[1] for item in _items_cache if item[0] == key), key or "")


def _slot(context: bpy.types.Context, port: str) -> dict | None:
    return next((s for s in _outfit(context).data.get(outfit.SLOTS) or [] if s["port"] == port), None)


def _port(context: bpy.types.Context, port: str) -> dict | None:
    return next((p for p in _outfit(context).data.get(outfit.PORTS) or [] if p["port"] == port), None)


def _choice_items(self, context: bpy.types.Context) -> list[tuple]:
    global _items_cache
    if context is None:
        return _items_cache
    slot = _slot(context, self.port)
    if slot is not None:
        character = state.get(context.scene)
        gender = str(armour_ops.block(character).get("gender") or "")
        try:
            pieces = armour_ops.catalogue(character).choices(slot.get("types") or [], gender)
        except ValueError:
            pieces = []
        new = armour.not_exported(pieces, gender, bpy.path.abspath(armour_ops.export_root(character)))
        _items_cache = [
            (p.key, p.name, NOT_EXPORTED if p.key in new else p.key, "IMPORT" if p.key in new else "NONE", index)
            for index, p in enumerate(pieces)
        ]
        return _items_cache
    port = _port(context, self.port)
    try:
        items = gear.load_items(bpy.path.abspath(armour_ops.export_root(state.get(context.scene)))).choices(port or {})
    except ValueError:
        items = []
    _items_cache = [(i.key, i.name, i.key, "NONE", index) for index, i in enumerate(items)]
    return _items_cache


def _apply(context: bpy.types.Context, port: str, key: str | None) -> str:
    """Put `key` on `port` (`None`: take it off) in the desired outfit; return "" or a plain fault.

    A take-off that changes nothing else, while no outfit call runs, is done in
    the scene at once (`armour_ops.take_off`); the rest asks StarBreaker.
    """
    if key is None:
        done = armour_ops.take_off(context, port)
        if done is not None:
            return done
    current = armour_ops.view_block(context.scene)
    if _slot(context, port) is not None:
        return armour_ops.request_outfit(context, outfit_calls.slot_after(current, port, key, _choice_name(key)))
    if _port(context, port) is None:
        return "This port is not in the outfit."
    return armour_ops.request_outfit(context, outfit_calls.port_after(current, port, key, _choice_name(key)))


def _tip(context: bpy.types.Context, port: str, action: str) -> str:
    row = _outfit(context).row(port) if context else None
    if row is None:
        return action
    if row.reason:
        return f"{row.label}: {row.reason}"
    return f"{row.label}: {row.current or 'empty'}.\n{action}"


class STARBREAKER_OT_character_pick(bpy.types.Operator):
    """Choose what goes on this slot or port"""

    bl_idname = "starbreaker.character_pick"
    bl_label = "Choose"
    bl_options = {"REGISTER", "UNDO", "INTERNAL"}
    bl_property = "choice"

    port: StringProperty(options={"HIDDEN"})  # type: ignore[assignment]
    choice: EnumProperty(name="Choice", items=_choice_items)  # type: ignore[assignment]

    @classmethod
    def description(cls, context: bpy.types.Context, properties) -> str:
        return _tip(context, properties.port, "Click to choose, with a search field.")

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return not operators.job_running(operators.PROGRESS_KEY) and operators.is_current_export(cls, context)

    def invoke(self, context: bpy.types.Context, event: bpy.types.Event) -> set[str]:
        row = _outfit(context).row(self.port)
        if row is None or row.reason:
            self.report({"INFO"}, row.reason if row else "This slot is not in the outfit.")
            return {"CANCELLED"}
        context.window_manager.invoke_search_popup(self)
        return {"RUNNING_MODAL"}

    def execute(self, context: bpy.types.Context) -> set[str]:
        message = _apply(context, self.port, self.choice)
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


class STARBREAKER_OT_character_clear(bpy.types.Operator):
    """Take the piece or item off this slot or port"""

    bl_idname = "starbreaker.character_clear"
    bl_label = "Clear"
    bl_options = {"REGISTER", "UNDO", "INTERNAL"}

    port: StringProperty(options={"HIDDEN"})  # type: ignore[assignment]

    @classmethod
    def description(cls, context: bpy.types.Context, properties) -> str:
        return _tip(context, properties.port, "Click to take it off.")

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return not operators.job_running(operators.PROGRESS_KEY) and operators.is_current_export(cls, context)

    def execute(self, context: bpy.types.Context) -> set[str]:
        message = _apply(context, self.port, None)
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


def _draw_row(layout: bpy.types.UILayout, row: outfit.Row, *, show_label: bool = True, pending: bool = False) -> None:
    column = layout.column(align=True)
    if show_label:
        column.label(text=row.label)
    line = column.row(align=True)
    if row.reason:
        line.enabled = False
        line.label(text=row.reason, icon="LOCKED")
        return
    line.active = bool(row.current) or pending  # dimmed when empty, still clickable
    pick = line.operator(
        STARBREAKER_OT_character_pick.bl_idname,
        text=row.current or "Empty",
        # The clock: a call brings this choice (WOR-1918).
        icon="SORTTIME" if pending else "CHECKMARK" if row.current else "ADD",
    )
    pick.port = row.port
    if row.current:
        line.operator(STARBREAKER_OT_character_clear.bl_idname, text="", icon="X").port = row.port


def _draw_picture(layout: bpy.types.UILayout, context: bpy.types.Context, units: float) -> None:
    icon = picture.icon_id(context.scene)
    if icon:
        layout.template_icon(icon_value=icon, scale=units)
    else:
        layout.operator(picture.STARBREAKER_OT_character_picture.bl_idname, icon="IMAGE_DATA")


def _region_units(context: bpy.types.Context) -> float:
    region = context.region
    if region is None:
        return 0.0
    return region.width / (20 * context.preferences.system.ui_scale)


def _draw_column(layout: bpy.types.UILayout, rows: list[outfit.Row], height: float, pending: set[str]) -> None:
    """Rows spread over `height` UI units, so they run beside the whole picture."""
    column = layout.column()
    gap = max(0.0, height - 2.2 * len(rows)) / max(1, len(rows))
    for row in rows:
        if gap:
            space = column.column()
            space.scale_y = gap
            space.label(text="")
        _draw_row(column, row, pending=row.port in pending)


def _draw_map(layout: bpy.types.UILayout, context: bpy.types.Context, rows: list[outfit.Row], units: float,
              pending: set[str]) -> None:
    """Three columns: rows left, the picture in the middle, rows right."""
    left, right = outfit.alternate_sides(rows)
    side, middle = 0.34, 0.32  # shares of the width
    picture_units = units * middle
    split = layout.split(factor=side)
    _draw_column(split.column(), left, picture_units, pending)
    rest = split.split(factor=middle / (1 - side))
    _draw_picture(rest.column(), context, picture_units)
    _draw_column(rest.column(), right, picture_units, pending)


def _slot_rows(scene) -> list[outfit.Row]:
    character = state.get(scene)
    data = outfit.Outfit(armour_ops.view_block(scene))
    rows = data.rows(outfit.SLOTS, character.slot_category)
    return outfit.order_by_height(rows, picture.anchor_heights(character.package_root))


def draw_slots(layout: bpy.types.UILayout, context: bpy.types.Context, character) -> None:
    layout.row().prop(character, "slot_category", expand=True)
    rows = _slot_rows(context.scene)
    pending = armour_ops.pending_ports(context.scene)
    if not rows:
        name = "armour" if character.slot_category == armour.ARMOUR else "clothes"
        layout.label(text=f"The outfit has no {name} slots.", icon="INFO")
        return
    if character.slot_category == armour.ARMOUR:
        sets = layout.column(align=True)
        sets.label(text="Set")
        sets.operator(armour_ops.STARBREAKER_OT_character_set.bl_idname, text="Search a set ...", icon="VIEWZOOM")
    units = _region_units(context)
    if units >= THREE_COLUMN_UNITS:
        _draw_map(layout, context, rows, units, pending)
        return
    # A narrow sidebar: full-width rows (no cut names); the map opens in a wide pop-up.
    call = layout.operator("wm.call_panel", text="Outfit map", icon="OUTLINER_OB_ARMATURE")
    call.name = STARBREAKER_PT_character_outfit_map.bl_idname
    call.keep_open = True
    for row in rows:
        _draw_row(layout, row, pending=row.port in pending)


class STARBREAKER_PT_character_outfit_map(bpy.types.Panel):
    """The slot map in a wide pop-up (`wm.call_panel`), for a narrow sidebar"""

    bl_label = "Outfit"
    bl_idname = "STARBREAKER_PT_character_outfit_map"
    bl_space_type = "VIEW_3D"
    bl_region_type = "WINDOW"
    bl_ui_units_x = 40

    def draw(self, context: bpy.types.Context) -> None:
        character = state.get(context.scene)
        self.layout.label(text="Outfit", icon="MOD_CLOTH")
        self.layout.row().prop(character, "slot_category", expand=True)
        rows = _slot_rows(context.scene)
        if rows:
            _draw_map(self.layout, context, rows, self.bl_ui_units_x, armour_ops.pending_ports(context.scene))


class STARBREAKER_OT_character_fill_magazines(bpy.types.Operator):
    """Put the default magazines of the carried weapons on the free ports that take them"""

    bl_idname = "starbreaker.character_fill_magazines"
    bl_label = "Fill magazines for my weapons"
    bl_options = {"REGISTER", "INTERNAL"}

    @classmethod
    def poll(cls, context: bpy.types.Context) -> bool:
        return not operators.job_running(operators.PROGRESS_KEY) and operators.is_current_export(cls, context) and state.get(context.scene).package_root is not None

    def execute(self, context: bpy.types.Context) -> set[str]:
        from . import armour_scene  # bpy work, kept out of the import of the panel

        character = state.get(context.scene)
        current = armour_ops.view_block(context.scene)
        rows = current.get(outfit.PORTS) or []
        root = character.package_root
        worn = json.loads(root.get(armour_scene.PROP_OUTFIT) or "{}") if root is not None else {}
        try:
            catalogue = gear.load_items(bpy.path.abspath(armour_ops.export_root(character)))
        except ValueError as exc:
            self.report({"ERROR"}, str(exc))
            return {"CANCELLED"}
        filled = gear.fill_magazine_rows(rows, worn, catalogue)
        if gear.attach_list(filled) == gear.attach_list(rows):
            self.report({"INFO"}, "No free port takes a magazine of the carried items.")
            return {"CANCELLED"}
        message = armour_ops.request_outfit(context, dict(current, ports=filled))
        if message:
            self.report({"ERROR"}, message)
            return {"CANCELLED"}
        return {"FINISHED"}


def draw_ports(layout: bpy.types.UILayout, context: bpy.types.Context, character) -> None:
    data = outfit.Outfit(armour_ops.view_block(context.scene))
    pending = armour_ops.pending_ports(context.scene)
    rows = outfit.order_by_height(data.rows(outfit.PORTS), picture.anchor_heights(character.package_root))
    for line in data.data.get("removed") or []:
        layout.label(text=f"Removed: {line}", icon="ERROR")
    if not rows:
        layout.label(text="The outfit has no item ports.", icon="INFO")
        return
    layout.operator(STARBREAKER_OT_character_fill_magazines.bl_idname, icon="ADD")
    owners: dict[str, list[outfit.Row]] = {}
    for row in rows:
        owners.setdefault(row.owner, []).append(row)
    for owner, group in owners.items():
        box = layout.box()
        box.label(text=f"On the {owner}" if owner else "On the body", icon="LINKED")
        grid = box.grid_flow(row_major=True, columns=0, even_columns=True, align=False)
        for row in group:
            _draw_row(grid, row, pending=row.port in pending)


def draw_hotspot_switch(layout: bpy.types.UILayout, character, prop: str) -> None:
    layout.prop(character, prop, text="", icon="RESTRICT_SELECT_OFF", emboss=False)


CLASSES = (
    STARBREAKER_OT_character_pick,
    STARBREAKER_OT_character_clear,
    STARBREAKER_OT_character_fill_magazines,
    STARBREAKER_PT_character_outfit_map,
)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)


def unregister() -> None:
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
