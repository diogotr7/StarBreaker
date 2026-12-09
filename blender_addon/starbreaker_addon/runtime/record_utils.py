"""Submaterial / layer / texture-reference record helpers.

Extracted in Phase 7.3. Pure functions over ``SubmaterialRecord``,
``LayerManifestEntry`` and ``TextureReference``.
"""

from __future__ import annotations

from typing import Any

from ..manifest import (
    PaletteRecord,
    SubmaterialRecord,
    TextureReference,
)
from ..palette import palette_color


def _mean_triplet(value: tuple[float, float, float] | None) -> float | None:
    if value is None:
        return None
    return sum(value) / 3.0


def _triplet_from_value(value: Any) -> tuple[float, float, float] | None:
    if not isinstance(value, (list, tuple)) or len(value) < 3:
        return None
    try:
        return (float(value[0]), float(value[1]), float(value[2]))
    except (TypeError, ValueError):
        return None


def _triplet_from_string(value: Any) -> tuple[float, float, float] | None:
    if not isinstance(value, str):
        return None
    parts = [part.strip() for part in value.split(",")]
    if len(parts) < 3:
        return None
    try:
        return (float(parts[0]), float(parts[1]), float(parts[2]))
    except (TypeError, ValueError):
        return None


def _triplet_from_any(value: Any) -> tuple[float, float, float] | None:
    return _triplet_from_value(value) or _triplet_from_string(value)


def _optional_float_public_param(submaterial: SubmaterialRecord, *names: str) -> float | None:
    for name in names:
        value = submaterial.public_params.get(name)
        if value is None:
            continue
        try:
            return float(value)
        except (TypeError, ValueError):
            continue
    return None


def _matching_texture_reference(
    textures: list[TextureReference],
    *,
    slots: tuple[str, ...] = (),
    roles: tuple[str, ...] = (),
    alpha_semantic: str | None = None,
) -> TextureReference | None:
    for texture in textures:
        if slots and texture.slot not in slots:
            continue
        if roles and texture.role not in roles:
            continue
        if alpha_semantic is not None and texture.alpha_semantic != alpha_semantic:
            continue
        if texture.export_path:
            return texture
    for texture in textures:
        if slots and texture.slot not in slots:
            continue
        if roles and texture.role not in roles:
            continue
        if alpha_semantic is not None and texture.alpha_semantic != alpha_semantic:
            continue
        return texture
    return None


def _submaterial_texture_reference(
    submaterial: SubmaterialRecord,
    *,
    slots: tuple[str, ...] = (),
    roles: tuple[str, ...] = (),
    alpha_semantic: str | None = None,
) -> TextureReference | None:
    return _matching_texture_reference(
        [*submaterial.texture_slots, *submaterial.direct_textures, *submaterial.derived_textures],
        slots=slots,
        roles=roles,
        alpha_semantic=alpha_semantic,
    )


def _public_param_triplet(submaterial: SubmaterialRecord, *names: str) -> tuple[float, float, float] | None:
    for name in names:
        triplet = _triplet_from_any(submaterial.public_params.get(name))
        if triplet is not None:
            return triplet
    return None


def _authored_attribute_triplet(submaterial: SubmaterialRecord, *names: str) -> tuple[float, float, float] | None:
    wanted = set(names)
    for attribute in submaterial.raw.get("authored_attributes", []):
        if attribute.get("name") not in wanted:
            continue
        triplet = _triplet_from_any(attribute.get("value"))
        if triplet is not None:
            return triplet
    return None


def _resolved_submaterial_palette_color(
    submaterial: SubmaterialRecord,
    palette: PaletteRecord | None,
) -> tuple[float, float, float] | None:
    if palette is None:
        return None
    channel = submaterial.palette_routing.material_channel
    if channel is not None:
        return palette_color(palette, channel.name)
    if submaterial.shader_family == "GlassPBR":
        return palette_color(palette, "glass")
    return None


