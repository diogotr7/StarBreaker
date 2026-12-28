"""What a finished file keeps for its other paints, so that ``fleet_compare.py`` compares only the paint that shows (WOR-3923).

The new way has the parts of every paint in one file (``runtime/paint_table.py``). The old way has one paint. Two things of the
other paints stay in the file after the table itself is taken off:

- a projected decal that this paint does not draw: a decal object that is hidden (``starbreaker_paint_hidden``);
- the decal offset of a part that has no decal in this paint: a modifier that is off (``starbreaker_paint_lifts`` -1). When
  another paint has its own vertex group, the modifier names that group: ``starbreaker_decal_offset_<n>``, not the plain name.

A part is left out only when the table says that it is not of this paint AND the file does not draw it. When the two do not
agree, it stays and is a difference. No ``bpy`` here: ``fleet_compare_blender.py`` calls these.
The weights in a vertex group are not in a snapshot, so a wrong group with the right name is not found here.
"""

from __future__ import annotations

import json

NOTE = "fleet_compare_offset"  # on an object of the saved copy, until the snapshot is taken
OFFSET_MODIFIER, OFFSET_GROUP = "StarBreaker Decal Offset", "starbreaker_decal_offset"


def paint_number(paints: str | None, active: str | None) -> int | None:
    """The number of the paint that shows. None: the file has no table."""
    if not paints:
        return None
    return [paint["id"] for paint in json.loads(paints)["paints"]].index(active)


def kept_for_another_paint(custom, paint: int | None, *, hide_render: bool, hide_viewport: bool) -> str | None:
    """``decal`` for a projected decal of another paint that nothing shows."""
    hidden = custom.get("starbreaker_paint_hidden")
    is_decal = custom.get("starbreaker_decal_projector") is not None
    return "decal" if paint is not None and is_decal and hidden is not None and hidden[paint] and hide_render and hide_viewport else None


def lift_kept(custom, paint: int | None, group: str, shows: bool) -> str | None:
    """``off``: no decal in this paint and the modifier is off. ``group``: on, with the group that the table names for this paint."""
    lifts = custom.get("starbreaker_paint_lifts")
    if paint is None or lifts is None:
        return None
    if lifts[paint] == -1:
        return None if shows else "off"
    return "group" if shows and lifts[paint] > 0 and group == f"{OFFSET_GROUP}_{lifts[paint]}" else None


def plain_offsets(snapshot: dict) -> dict:
    """Do what the ``NOTE`` of each object says, and take the note away."""
    for obj in snapshot["content"]["objects"].values():
        note = obj["custom"].pop(NOTE, None)
        if note == "off":
            obj["modifiers"] = [modifier for modifier in obj["modifiers"] if modifier["name"] != OFFSET_MODIFIER]
        elif note == "group":
            for modifier in obj["modifiers"]:
                if modifier["name"] == OFFSET_MODIFIER:
                    modifier["vertex_group"] = OFFSET_GROUP
    return snapshot
