"""Relief decal faces that lie over a light and draw no host clone (WOR-3689).

A face without a host clone draws the multiply overlay (``relief_pom_overlay.py``), which darkens
all that is under it, the glow of a light too. The dark recess of a relief sheet then makes a lit
lamp black: the lamps of the Gladiator, and of the tractor beam of the Caterpillar. The game
blends a relief decal into the surface values below, which hold no glow, and a host clone keeps the glow of its
host too (``relief_pom_host_material.py``). The overlay cannot tell glow from reflected light, so
over a light the relief draws clear: the glow is nearly all that shows there. The faces beside
the light keep the overlay; the exporter and the foreign host pass cut a face at the border of a light.

A light that blends (a glow card) is no host of a decal, so no ray at the hosts finds it. The pass
looks for those lights apart: one drawn between the relief and the host shows there. One that the
exporter lifts over the relief under it changes nothing: the relief beside the glow stays (WOR-3725).

- ``light_slots(host_slots)`` -> the (object number, slot) of each host that is a light.
- ``blended_light_slots(slots)`` -> the slots of each object that draw a light that blends.
- ``faces_over_light(rays, triangles_of, light_at)`` -> the faces that lie mostly over a light.
"""

from __future__ import annotations

import json
from functools import lru_cache
from typing import Any, Callable, Iterable

from ..constants import PROP_SUBMATERIAL_JSON
from .relief_pom_host_foreign_cover import cover_kind, grid_weights
from .relief_pom_kind import illum_payload_draws_blended


@lru_cache(maxsize=1024)
def _light(raw: str) -> str | None:
    """``"opaque"`` or ``"blended"`` for the submaterial record of a light, else None."""
    payload = json.loads(raw)
    if cover_kind(payload) != "light":
        return None
    return "blended" if illum_payload_draws_blended(payload) else "opaque"


def light_slots(host_slots: list[dict[int, Any]]) -> set[tuple[int, int]]:
    """``host_slots``: per object, slot -> host material."""
    return {
        (number, slot)
        for number, slots in enumerate(host_slots)
        for slot, material in slots.items()
        if _light(material.get(PROP_SUBMATERIAL_JSON) or "{}")
    }


def blended_light_slots(slots: list[dict[int, Any]]) -> list[dict[int, Any]]:
    """``slots``: per object, slot -> material."""
    return [
        {
            slot: material
            for slot, material in of_object.items()
            if _light(material.get(PROP_SUBMATERIAL_JSON) or "{}") == "blended"
        }
        for of_object in slots
    ]


def faces_over_light(
    rays: Iterable[tuple[int, Any, Any, float, float]],
    triangles_of: Callable[[int], list[tuple[Any, float]]],
    light_at: Callable[[Any, Any, float, float], bool | None],
) -> set[int]:
    """The faces of ``rays`` (face, world point inside it, normal, reach, lift) with a light
    under that point and under more of their area than any other surface. ``triangles_of(face)``:
    (world corners, area) of its triangles. ``light_at(point, normal, reach, lift)``: whether the
    surface that shows there is a light, None without one."""
    weights = grid_weights()
    out = set()
    for face, point, normal, reach, lift in rays:
        if not light_at(point, normal, reach, lift):  # most faces: one ray
            continue
        light = other = 0.0
        for (a, b, c), area in triangles_of(face):
            for u, v, w in weights:
                found = light_at(a * u + b * v + c * w, normal, reach, lift)
                light += area * (found is True)
                other += area * (found is False)
        if light > other:
            out.add(face)
    return out
