"""What the add-on needs of the engine's light rules (``docs/engine-light-ambient-exposure-rule.md``).

The exporter writes the lamps (``light_power.rs``). The add-on changes their energy with the light state
(``_light_energy_to_blender``), and the probe fill needs to know the engine Ambient lights (``is_ambient``,
``affects_surfaces``). No bpy at import.
"""

from __future__ import annotations

from ..constants import (
    GLTF_PBR_WATTS_TO_LUMENS,
    LIGHT_CANDELA_TO_WATT,
    LIGHT_VISUAL_GAIN,
    LUMENS_PER_WATT_WHITE,
    SC_LIGHT_CANDELA_SCALE,
)


def _light_energy_to_blender(
    intensity_candela_proxy: float,
    blender_light_type: str,
    *,
    intensity_raw: float | None = None,
    semantic_light_kind: str | None = None,
    power_per_intensity: float | None = None,
) -> float:
    """Convert a Star Citizen light intensity to Blender light energy.

    With ``power_per_intensity`` (the engine rule, on each lamp in ``starbreaker_light_power_per_intensity``) the energy is ``intensity_raw * power_per_intensity``. The legacy
    conversion below remains for old packages, ambient lights and suns.

    Blender Point/Spot/Area lights take Watts of radiant flux; Sun lights take
    W/m^2 (irradiance). SC intensities are treated as KHR_lights_punctual-style
    candela values: luminous flux = ``intensity * 4π``, radiant flux =
    flux / 683 lm/W. An empirical ``LIGHT_VISUAL_GAIN`` multiplier compensates
    for the engine's much brighter in-game response so dim interior fixtures
    still illuminate correctly. Sun retains the legacy lux→W/m^2 ratio.

    See ``docs/star-citizen-lighting-research.md``.
    """
    if power_per_intensity is not None and intensity_raw is not None:
        return max(float(intensity_raw), 0.0) * float(power_per_intensity)
    intensity_candela_proxy = max(float(intensity_candela_proxy), 0.0)
    semantic = str(semantic_light_kind or "").strip().lower()
    if blender_light_type == "SUN":
        return intensity_candela_proxy / GLTF_PBR_WATTS_TO_LUMENS
    if blender_light_type == "AREA":
        lumens = float(intensity_raw) if intensity_raw is not None else intensity_candela_proxy / SC_LIGHT_CANDELA_SCALE
        return max(lumens, 0.0) / LUMENS_PER_WATT_WHITE
    if semantic == "ambient_proxy":
        return intensity_candela_proxy * LIGHT_CANDELA_TO_WATT
    return intensity_candela_proxy * LIGHT_CANDELA_TO_WATT * LIGHT_VISUAL_GAIN


def affects_surfaces(raw: dict) -> bool:
    """False only for ``affects_objects = false`` (flare / fog light); null keeps the light."""
    return raw.get("affects_objects") is not False


def is_ambient(raw: dict) -> bool:
    """An engine Ambient light (``light_type`` Ambient, or the export's ``ambient_proxy`` kind)."""
    semantic = str(raw.get("semantic_light_kind") or "").strip().lower()
    light_type = str(raw.get("light_type") or "").strip().lower()
    return semantic == "ambient_proxy" or light_type == "ambient"
