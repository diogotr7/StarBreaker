"""Engine light rule for Blender light power (bpy-free, WOR-1331).

Star Engine lights a surface at distance ``d`` with ``I * rb^2 / d^2``
(``I`` = authored intensity, ``rb`` = bulb radius, far field of
``attenuationTweak`` ``t``), and a Planar light with ``I * solid angle`` of
its rectangle. Blender's point light of power ``P`` gives ``P / (4 pi^2 d^2)``
(measured in Blender 5.3.1). So the power per unit intensity below keeps the
render in engine scene units. Rule: ``docs/engine-light-ambient-exposure-rule.md``.
"""
import math


def power_per_intensity(blender_type: str, raw: dict) -> float | None:
    """Blender power for intensity 1, or None when the engine rule does not apply.

    None for a Sun, for an Ambient light (its own engine rule:
    ``saturate(1 - (d/R)^2)^2``, no inverse square; TODO: port it when a
    package needs it), and for an old package without the authored fields.
    """
    semantic = str(raw.get("semantic_light_kind") or "").strip().lower()
    light_type = str(raw.get("light_type") or "").strip().lower()
    if blender_type == "SUN" or semantic == "ambient_proxy" or light_type == "ambient":
        return None
    if blender_type == "AREA":
        width, height = raw.get("plane_width_m"), raw.get("plane_height_m")
        if width is None or height is None:
            return None
        return math.pi ** 2 * float(width) * float(height)
    bulb, tweak = raw.get("bulb_radius_m"), raw.get("attenuation_tweak")
    if bulb is None or tweak is None:
        return None
    return 4.0 * math.pi ** 2 * float(bulb) ** 2 / float(tweak) ** 2


def affects_surfaces(raw: dict) -> bool:
    """False only for ``affects_objects = false`` (flare / fog light); null keeps the light."""
    return raw.get("affects_objects") is not False
