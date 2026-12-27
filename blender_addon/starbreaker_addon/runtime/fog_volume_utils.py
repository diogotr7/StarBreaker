"""bpy-free reading of ``interiors[].fog_volumes[]`` records (contract: "Fog volumes (WOR-1965)").

The engine renders a FogVolume entity into its froxel volumetric fog (``VolFog_Texture``),
which ``VolFog_Apply`` puts on the view as ``colour · transmittance + in-scatter``. The add-on
gives Cycles the same medium: a volume object of the entity's shape with a Principled Volume
whose density is the engine's density function (``importer/fog_volumes.py``).

Engine rule, read from the game's own passes in the WOR-1860 ``int_cockpit`` RenderDoc capture
(WOR-1957; ``InjectFogDensityCS``, ``InjectInscatteringCS``, ``RaymarchCS``):

- Upload (``FogVolumeInjectInfo``): ``globalDensity × 0.1``, ``densityOffset × 0.001``,
  ``invSoftEdgeLerp = 1 / softEdges``, ``noiseOffset = densityNoiseOffset``, an object-space
  matrix of scale ``2 / size`` (``size`` = full edge lengths; the shape is the unit box or sphere).
- Density at object-space point ``p`` (``[-1, 1]``): box points map to the unit sphere
  (``q = p · sqrt(1 − p.yzx²/2 − p.zxy²/2 + p.yzx²·p.zxy²/3)``; an ellipsoid keeps ``q = p``),
  ``soft = smoothstep(clamp(clamp(1 − |q|², 0, 1) · invSoftEdgeLerp, 0, 1))`` and
  ``density = clamp(noiseOffset) · 0.1·globalDensity · (soft · heightFalloff − 0.001·densityOffset)``.
- Medium: ``σs = density · ScatterCoefficient`` with colour ``color`` (in-scatter × colour ×
  density), ``σt = density · ExtinctionCoefficient``. The capture has ScatterCoefficient 1 and
  ExtinctionCoefficient 0.3 (view constants, not in the export): Cycles needs ``σt ≥ σs``, so
  the volume has ``σt = σs`` (a ~1 m path in a 0.02 /m medium loses 2% where the engine loses 0.6%).

``NOT_MODELLED`` names the fields the medium does not read: height falloff (``exp(−Δz·scale/64)``,
a few percent across a room), the ramp, animated noise, the area clip, and the HDR / global fog
colour options. ``fog_volume_report`` lists their values per volume.

Ambient term (WOR-2466 Clipper capture, ``InjectInscatteringCS``; formula in WOR-2466's notes):
the engine fog's "GI" is its environment probes. At voxel ``x`` with view direction ``v``
(camera to voxel), in probe list order with coverage ``a`` (from 0),
``A += DiffuseCube_k(v) · colour_k · w_k · (1 − a)``, ``a += w_k · (1 − a)`` (alpha
``attenuationParams.z`` taken as 1, as for the surface fill), with ``w_k = fog_probe_weight`` of
the box coordinates of ``x``; then each Ambient light scales ``A`` by ``fog_ambient_light_gain``.
No phase function. The in-scatter is ``A · colour · density`` per unit length (``Scatter = 1``).
"""

from __future__ import annotations

from typing import Any, Sequence

import numpy as np

from .env_probe_utils import probe_attenuation

#: ``InjectInscatteringCS`` weighs each probe by ``smoothstep(sat(1.25 · sat(1 − |s|²)))`` (a
#: literal 1.25 in the SPIR-V, not the probe's ``attenuation_falloff_max``): that is
#: ``probe_attenuation`` with a falloff of ``1 / 1.25``.
FOG_PROBE_FALLOFF_MAX = 1.0 / 1.25
#: ``sat(5 · (1 − d/r))`` in the fog's Ambient-light weight (``InjectInscatteringCS`` literal).
FOG_AMBIENT_EDGE_SCALE = 5.0

#: How much farther out the faces of each volume are than those of the volume before it, in metres
#: (WOR-4181). Cycles goes on from a face at the next larger distance (``intersection_t_offset``), so of
#: two faces at the same distance it sees one: with two boxes that touch, it then loses a fog or keeps
#: it too long. So no two volumes can have a face in one plane. The step is only more than the rounding
#: of a ray, and the exporter has the same one (``FOG_FACE_STEP`` in ``blend_assembly/fog_volumes.rs``).
FOG_FACE_STEP_M = 1e-4

VOLUME_TYPE_SHAPES = {0: "ellipsoid", 1: "box"}

# Host upload factors (``FogVolumeInjectInfo``, WOR-1957 capture; see the module doc).
ENGINE_DENSITY_SCALE = 0.1
ENGINE_DENSITY_OFFSET_SCALE = 0.001

NOT_MODELLED = (
    "fallOffDirLong",
    "fallOffDirLati",
    "fallOffShift",
    "fallOffScale",
    "rampStart",
    "rampEnd",
    "rampInfluence",
    "densityNoiseScale",
    "densityNoiseTimeFrequency",
    "densityNoiseSize",
    "densityNoiseWindInfluence",
    "hdrDynamic",
    "useGlobalFogColor",
    "affectsThisAreaOnly",
    "maxDistance",
)


def _vec(value: Any, keys: tuple[str, str, str]) -> tuple[float, float, float] | None:
    if not isinstance(value, dict) or any(key not in value for key in keys):
        return None
    return tuple(float(value[key]) for key in keys)  # type: ignore[return-value]


def fog_shape(params: dict) -> str | None:
    """``"ellipsoid"`` or ``"box"``; None for a ``volumeType`` the add-on does not know."""
    volume_type = params.get("volumeType")
    return VOLUME_TYPE_SHAPES.get(int(volume_type)) if isinstance(volume_type, (int, float)) else None


def fog_size(params: dict) -> tuple[float, float, float] | None:
    return _vec(params.get("size"), ("x", "y", "z"))


def fog_half_apart(half: Sequence[float], scale: Sequence[float], number: int) -> tuple[float, ...]:
    """Half of the size, with the faces of built volume ``number`` out by its steps (``FOG_FACE_STEP_M``)."""
    return tuple(edge + FOG_FACE_STEP_M * number / abs(axis) for edge, axis in zip(half, scale))


def fog_color(params: dict) -> tuple[float, float, float] | None:
    return _vec(params.get("color"), ("r", "g", "b"))


def fog_density(params: dict) -> float | None:
    value = params.get("globalDensity")
    return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) else None


def _number(params: dict, key: str) -> float | None:
    value = params.get(key)
    return float(value) if isinstance(value, (int, float)) and not isinstance(value, bool) else None


def fog_medium(params: dict) -> dict[str, Any]:
    """The engine's uploaded density terms (module doc). ``inv_soft_edge`` is None for a hard
    edge (``softEdges`` 0: the smoothstep is 1 everywhere inside)."""
    soft = _number(params, "softEdges")
    offset = _number(params, "densityOffset")
    noise_offset = _number(params, "densityNoiseOffset")
    return {
        "density": ENGINE_DENSITY_SCALE * (fog_density(params) or 0.0),
        "offset": ENGINE_DENSITY_OFFSET_SCALE * (offset or 0.0),
        "inv_soft_edge": 1.0 / soft if soft is not None and soft > 0.0 else None,
        "noise_offset": min(max(noise_offset, 0.0), 1.0) if noise_offset is not None else 1.0,
    }


def soft_edge_weight(p: tuple[float, float, float], shape: str, inv_soft_edge: float | None) -> float:
    """The engine's soft-edge factor at object-space point ``p`` (reference for the node graph)."""
    if inv_soft_edge is None:
        return 1.0
    x2, y2, z2 = (value * value for value in p)
    if shape == "box":
        sq = (x2 * (1 - y2 / 2 - z2 / 2 + y2 * z2 / 3),
              y2 * (1 - z2 / 2 - x2 / 2 + z2 * x2 / 3),
              z2 * (1 - x2 / 2 - y2 / 2 + x2 * y2 / 3))
    else:
        sq = (x2, y2, z2)
    t = min(max(min(max(1.0 - sum(sq), 0.0), 1.0) * inv_soft_edge, 0.0), 1.0)
    return t * t * (3.0 - 2.0 * t)


def fog_probe_weight(cube: Any) -> np.ndarray:
    """A probe's weight on the fog at box coordinates ``cube`` (box faces at ±1; module doc)."""
    return probe_attenuation(cube, FOG_PROBE_FALLOFF_MAX)


def fog_ambient_light_gain(colour: Sequence[float], radius: float, distance: float) -> np.ndarray:
    """Factor of an engine Ambient light on the fog's probe term: ``mix(1, C, m)`` with
    ``m = (sat(1 − (d/r)²) · sat(5 · (1 − d/r))²)²`` (no ``NdotL``: a voxel has no normal)."""
    ratio = float(distance) / float(radius)
    edge = min(max(FOG_AMBIENT_EDGE_SCALE * (1.0 - ratio), 0.0), 1.0)
    m = (min(max(1.0 - ratio * ratio, 0.0), 1.0) * edge * edge) ** 2
    return 1.0 + (np.asarray(colour, dtype=np.float64) - 1.0) * m


def fog_skip_reason(record: Any) -> str | None:
    """Why a record builds no volume, or None. A field missing from ``params`` is a skip
    (named), never a default: the exporter resolves every field against the record."""
    params = record.params
    if not params:
        return "params_missing"
    if params.get("active") is False:
        return "inactive"
    if fog_shape(params) is None:
        return f"volume_type_unknown:{params.get('volumeType')}"
    size = fog_size(params)
    if size is None:
        return "size_missing"
    if min(size) <= 0.0 or min(abs(value) for value in record.scale) <= 0.0:
        return "zero_size"
    if fog_color(params) is None:
        return "color_missing"
    density = fog_density(params)
    if density is None:
        return "density_missing"
    if density <= 0.0:
        return "zero_density"
    return None


def fog_report_row(record: Any, interior_name: str) -> dict[str, Any]:
    params = record.params
    return {
        "name": record.name,
        "interior": interior_name,
        "skip": fog_skip_reason(record),
        "shape": fog_shape(params),
        "size": fog_size(params),
        "scale": list(record.scale),
        "density": fog_density(params),
        "color": fog_color(params),
        "medium": fog_medium(params),
        "not_modelled": {key: params[key] for key in NOT_MODELLED if key in params},
    }
