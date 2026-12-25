"""Palette-centric helpers pulled out of the monolithic runtime module.

Extracted in Phase 7.3. Pure functions over ``PaletteRecord``.
"""

from __future__ import annotations

import hashlib
import json
import math

from ..manifest import PaletteRecord
from ..palette import (
    palette_color,
    palette_decal_color,
    palette_finish_specular,
)


def _palette_decal_or_fallback(
    palette: PaletteRecord | None,
    decal_channel: str,
) -> tuple[float, float, float]:
    return palette_decal_color(palette, decal_channel) or (1.0, 1.0, 1.0)


def _palette_channel_has_iridescence(
    palette: PaletteRecord | None,
    channel_name: str,
) -> bool:
    if palette is None:
        return False
    channel = channel_name.lower()
    if channel not in {"primary", "secondary", "tertiary"}:
        return False
    facing = palette_finish_specular(palette, channel)
    if facing is None:
        return False
    grazing = palette_color(palette, channel)
    specular_chroma = max(facing) - min(facing)
    if specular_chroma < 0.10:
        return False
    color_distance = math.sqrt(
        (facing[0] - grazing[0]) ** 2
        + (facing[1] - grazing[1]) ** 2
        + (facing[2] - grazing[2]) ** 2
    )
    return color_distance >= 0.12


def _palette_has_iridescence(palette: PaletteRecord | None) -> bool:
    """Return True when a palette's tertiary finish encodes visible angle-shift iridescence.

    Runtime hard-surface iridescence uses the tertiary finish specular as the
    facing endpoint and the tertiary base color as the grazing endpoint. Treat a
    palette as iridescent when that tertiary specular is visibly chromatic and
    meaningfully separated from the tertiary base color.
    """
    return any(
        _palette_channel_has_iridescence(palette, channel_name)
        for channel_name in ("primary", "secondary", "tertiary")
    )


#: To raise when the nodes of a palette group change.
PALETTE_GROUP_VERSION = "palette_group_v8"


def _palette_group_signature(palette: PaletteRecord) -> str:
    """Changes with the record of the palette. The exporter writes the same text on the groups
    that it makes (``crates/starbreaker-nodes/src/palette.rs``): change both."""
    record = json.dumps(palette.raw, sort_keys=True)
    return f"{PALETTE_GROUP_VERSION}:{hashlib.sha256(record.encode('utf-8')).hexdigest()}"
