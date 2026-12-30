"""The decal Displace offset on small duplicated or linked items (bpy-free).

The exporter writes the `StarBreaker Decal Offset` Displace modifier at 5 mm
on ship hull meshes (2 mm on a vehicle under 16 m) and 1 mm on everything else. On a small item (an FPS weapon or its magazine) that
lifts the decal relief visibly off the surface, so the ship importer's template
clones (WOR-2308), the CharacterBuilder's linked items (`link_item`,
WOR-2310) and its fresh build (`scene_import`, WOR-2317) all limit it with `limit_template_decal_offset`: to 0.5 % of the
object's smallest dimension, never above `DECAL_OFFSET_TEMPLATE_CAP`.

The exporter gives each object of a character the same limit (`decal_lift.rs`, WOR-4073): change both together.
"""

from __future__ import annotations

from typing import Any

from .constants import DECAL_OFFSET_MODIFIER_NAME, DECAL_OFFSET_TEMPLATE_CAP


def limit_template_decal_offset(obj: Any) -> None:
    """Lower the strength of `obj`'s decal offset modifier to the template limit."""
    modifiers = getattr(obj, "modifiers", None)
    if modifiers is None:
        return
    dimensions = tuple(float(value) for value in getattr(obj, "dimensions", ()) if float(value) > 0.0)
    relative_strength = min(dimensions) * 0.005 if dimensions else DECAL_OFFSET_TEMPLATE_CAP
    normalized_strength = min(DECAL_OFFSET_TEMPLATE_CAP, max(0.00001, relative_strength))
    for modifier in modifiers:
        if (
            getattr(modifier, "name", "") == DECAL_OFFSET_MODIFIER_NAME
            and getattr(modifier, "type", "") == "DISPLACE"
        ):
            modifier.strength = min(float(getattr(modifier, "strength", normalized_strength)), normalized_strength)
