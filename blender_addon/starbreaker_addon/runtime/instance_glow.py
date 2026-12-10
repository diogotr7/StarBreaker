"""Instance glow of a GeomLink-linked brush (WOR-1381 exporter, WOR-1382 add-on).

A baked light's ``<GeomLink BrushID>`` (scene.json ``lights[].geom_link_brush_key``)
names the brush whose instance glow the light drives; a ``*_Linked`` material has no
other glow. ``scene.blend`` carries the value on each object of the brush as the JSON
property ``starbreaker_instance_glow`` (``{"active": [r, g, b], "states": {name: [r, g, b]}}``,
``docs/decomposed-export-contract.md``, Light Records). The shader graph input
``Instance Glow`` reads the flat RGB property ``starbreaker_instance_glow_rgb`` through
an Attribute node of type Object (``importer/translated.py``), because an Attribute node
cannot read inside a JSON string.

bpy-free: ``linked_instance_glows`` (the exporter's rule, for ``import_package``, which
builds objects from scene.json), ``instance_glow_rgb`` (the value for a state) and
``sync_instance_glow`` (set the RGB property of one object).
"""

from __future__ import annotations

import json
import math
from typing import Any

from .constants import PROP_INSTANCE_GLOW_JSON, PROP_INSTANCE_GLOW_RGB

Rgb = tuple[float, float, float]


def kelvin_to_linear_rgb(kelvin: float) -> Rgb:
    """Colour temperature to linear RGB, clamped to 1000..40000 K.

    The Tanner Helland approximation of the exporter (``socpak::temperature_rgb``),
    so a ``use_temperature`` state has the colour the exporter gives it."""
    kelvin = max(1000.0, min(40000.0, float(kelvin)))
    temp = kelvin / 100.0
    if temp <= 66.0:
        r = 1.0
        g = max(0.0, min(255.0, 99.4708025861 * math.log(temp) - 161.1195681661)) / 255.0
    else:
        x = temp - 60.0
        r = max(0.0, min(1.0, 329.698727446 * (x ** -0.1332047592) / 255.0))
        g = max(0.0, min(1.0, 288.1221695283 * (x ** -0.0755148492) / 255.0))
    if temp >= 66.0:
        b = 1.0
    elif temp <= 19.0:
        b = 0.0
    else:
        b = max(0.0, min(255.0, 138.5177312231 * math.log(temp - 10.0) - 305.0447927307)) / 255.0
    return (r, g, b)


def _number(value: Any) -> float | None:
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return None
    return float(value)


def _state_glow(state: Any) -> Rgb | None:
    """Colour x ``intensity_raw`` of one light state, or ``None`` if it lacks either."""
    if not isinstance(state, dict):
        return None
    intensity = _number(state.get("intensity_raw"))
    if intensity is None:
        return None
    temperature = _number(state.get("temperature"))
    if state.get("use_temperature") is True and temperature is not None:
        colour = kelvin_to_linear_rgb(temperature)
    else:
        raw = state.get("color")
        if not isinstance(raw, (list, tuple)) or len(raw) < 3:
            return None
        parts = [_number(c) for c in raw[:3]]
        if any(c is None for c in parts):
            return None
        colour = tuple(parts)  # type: ignore[assignment]
    return (colour[0] * intensity, colour[1] * intensity, colour[2] * intensity)


def _scene_lights(scene: dict[str, Any]) -> list[dict[str, Any]]:
    owners: list[Any] = [*(scene.get("interiors") or []), *(scene.get("children") or [])]
    owners += [scene.get("root_entity"), scene]
    lights: list[dict[str, Any]] = []
    for owner in owners:
        if isinstance(owner, dict) and isinstance(owner.get("lights"), list):
            lights += [light for light in owner["lights"] if isinstance(light, dict)]
    return lights


def linked_instance_glows(scene: dict[str, Any]) -> dict[tuple[int, str], str]:
    """(interior index, brush key) to the ``starbreaker_instance_glow`` JSON text.

    The exporter's rule (``blend_assembly/instance_glow.rs``): over every light list,
    the lights whose ``geom_link_brush_key`` and ``source_container_index`` name the
    placement add state colour x ``intensity_raw`` x ``glow_multiplier``. ``active``
    sums each light's ``active_state``; ``states`` sums by state name. A light
    without ``glow_multiplier`` adds nothing."""
    sums: dict[tuple[int, str], tuple[list[float], dict[str, list[float]]]] = {}
    for light in _scene_lights(scene):
        brush = light.get("geom_link_brush_key")
        container = light.get("source_container_index")
        multiplier = _number(light.get("glow_multiplier"))
        if not isinstance(brush, str) or not isinstance(container, int) or multiplier is None:
            continue
        states = light.get("states") if isinstance(light.get("states"), dict) else {}
        glows = {name: glow for name, state in states.items() if (glow := _state_glow(state)) is not None}
        if not glows:
            continue
        active, by_state = sums.setdefault((container, brush), ([0.0, 0.0, 0.0], {}))
        for name, glow in glows.items():
            scaled = [c * multiplier for c in glow]
            if name == light.get("active_state"):
                active[:] = [a + s for a, s in zip(active, scaled)]
            total = by_state.setdefault(name, [0.0, 0.0, 0.0])
            total[:] = [t + s for t, s in zip(total, scaled)]
    return {
        key: json.dumps({"active": active, "states": dict(sorted(states.items()))})
        for key, (active, states) in sums.items()
    }


def instance_glow_rgb(text: Any, state_name: str | None = None) -> Rgb | None:
    """The glow of ``state_name`` (``None``: ``active``) in a ``starbreaker_instance_glow``
    JSON text, or ``None`` when the text has no value for it."""
    if not isinstance(text, str) or not text:
        return None
    try:
        payload = json.loads(text)
    except ValueError:
        return None
    if not isinstance(payload, dict):
        return None
    if state_name is None:
        value = payload.get("active")
    else:
        states = payload.get("states")
        value = states.get(state_name) if isinstance(states, dict) else None
    if not isinstance(value, (list, tuple)) or len(value) != 3:
        return None
    parts = [_number(c) for c in value]
    if any(c is None for c in parts):
        return None
    return (parts[0], parts[1], parts[2])  # type: ignore[return-value]


def sync_instance_glow(obj: Any, state_name: str | None = None, *, keep_existing: bool = False) -> bool:
    """Set the object's ``starbreaker_instance_glow_rgb`` from its JSON property.

    ``state_name`` ``None`` takes ``active``. ``keep_existing``: an object that already
    has the RGB (a light state chosen before the file was saved) keeps it. An object
    whose JSON has no value for the state keeps its value, as a light without that
    state does (``package_ops.apply_light_state``). True when the RGB was set."""
    if keep_existing and PROP_INSTANCE_GLOW_RGB in obj:
        return False
    rgb = instance_glow_rgb(obj.get(PROP_INSTANCE_GLOW_JSON), state_name)
    if rgb is None:
        return False
    obj[PROP_INSTANCE_GLOW_RGB] = list(rgb)
    return True
