"""Baked environment probe math (WOR-1825), bpy-free.

The engine's indoor fill with GI off is ``albedo · DiffuseCube(projectorMatrix · n) ·
intensity`` (``TiledLight_SampleDiffuseProbe_Default``, contract "Environment probes
(WOR-1823)"). The exported diffuse cube is the Lambert convolution
``(1/π) ∫ SpecularCube(ω) max(0, n·ω) dω`` of the specular cube (within 2-6 % per texel on
the Clipper's cubes, with the D3D face orientation below; mirrored faces miss by 18 %).
So a diffuse ray that sees ``SpecularCube(ω) · intensity`` in every direction gives Cycles
exactly the engine's term, for any material. ``importer/environment_probes.py`` builds that
as an emitting box seen by diffuse rays only; this module bakes the cube into the
equirectangular image the box samples.

Key functions: ``probe_skip_reason`` (which probes have a baked fill),
``faces_from_stacked`` (the ``dds_faces_stacked_y`` layout), ``cube_texel_directions``
(D3D cube face orientation, solid angles), ``cube_to_equirect`` (solid-angle-weighted
binning, Blender's Environment Texture mapping, rows bottom to top) and ``box_world_aabb``.
Engine Ambient lights on the probe term (WOR-1859): ``ambient_light_gain``,
``ambient_light_reaches_box`` and ``AMBIENT_RAY_DIRECTION_SCALE``.
"""

from __future__ import annotations

import math
from typing import Any, Sequence

import numpy as np

#: ``cube_layout`` the add-on reads.
CUBE_LAYOUT_STACKED_Y = "dds_faces_stacked_y"

#: Cube direction from a probe-frame direction, ``c = M · p``. The engine samples with
#: ``projectorMatrix · n``, a CPU constant not in the shader cache (contract, WOR-1823).
#: ``probe_axes`` (the default, WOR-1907): the cube's +X/+Y/+Z are the probe's own axes.
#: ``y_up``: the D3D Y-up reading, cube +Y = probe +Z; WOR-1903 showed it is wrong, kept for A/B.
CUBE_FROM_PROBE: dict[str, tuple[tuple[float, float, float], ...]] = {
    "probe_axes": ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0)),
    "y_up": ((1.0, 0.0, 0.0), (0.0, 0.0, 1.0), (0.0, 1.0, 0.0)),
}


def probe_skip_reason(probe: Any) -> str | None:
    """``None`` when the probe has a baked fill to draw, else why not.

    A run-time probe (``runtime``) shows what the engine captures, not the exported cube;
    a probe with no cube (the hangar's) keeps Cycles' own bounce."""
    if not probe.active:
        return "inactive"
    if probe.runtime:
        return "runtime_capture"
    if not probe.specular_cube:
        return "no_specular_cube"
    if probe.cube_layout != CUBE_LAYOUT_STACKED_Y:
        return f"cube_layout_unknown:{probe.cube_layout}"
    if min(probe.box_size_m) <= 0.0:
        return "empty_box"
    return None


def faces_from_stacked(rgb: np.ndarray) -> np.ndarray:
    """``(6n, n, 3)`` rows top to bottom (faces +X, −X, +Y, −Y, +Z, −Z) → ``(6, n, n, 3)``."""
    height, width = rgb.shape[:2]
    if height != 6 * width:
        raise ValueError(f"stacked cube must be width x 6*width, got {width} x {height}")
    return rgb.reshape(6, width, width, rgb.shape[2])


def _face_directions(face: int, x: np.ndarray, y: np.ndarray) -> np.ndarray:
    """D3D cube face orientation: ``x`` = column, ``y`` = row (down), both in [-1, 1]."""
    one = np.ones_like(x)
    return np.stack(
        [
            (one, -y, -x),
            (-one, -y, x),
            (x, one, y),
            (x, -one, -y),
            (x, -y, one),
            (-x, -y, -one),
        ][face],
        axis=-1,
    )


def cube_texel_directions(size: int) -> tuple[np.ndarray, np.ndarray]:
    """Unit direction ``(6, n, n, 3)`` and solid angle ``(6, n, n)`` of each texel centre."""
    coords = (np.arange(size) + 0.5) / size * 2.0 - 1.0
    x, y = np.meshgrid(coords, coords)
    raw = np.stack([_face_directions(face, x, y) for face in range(6)])
    length = np.linalg.norm(raw, axis=-1)
    solid_angle = (2.0 / size) ** 2 / length**3
    return raw / length[..., None], solid_angle


def sample_cube_nearest(faces: np.ndarray, directions: np.ndarray) -> np.ndarray:
    """Nearest texel of ``faces`` along each cube-space direction ``(..., 3)``."""
    size = faces.shape[1]
    d = directions.reshape(-1, 3)
    axis = np.argmax(np.abs(d), axis=1)
    major = d[np.arange(len(d)), axis]
    face = axis * 2 + (major < 0)
    inv = 1.0 / np.abs(major)
    # Invert _face_directions: (column x, row y) on each face.
    sx = np.select(
        [face == 0, face == 1, face == 2, face == 3, face == 4, face == 5],
        [-d[:, 2], d[:, 2], d[:, 0], d[:, 0], d[:, 0], -d[:, 0]],
    ) * inv
    sy = np.select(
        [face == 0, face == 1, face == 2, face == 3, face == 4, face == 5],
        [-d[:, 1], -d[:, 1], d[:, 2], -d[:, 2], -d[:, 1], -d[:, 1]],
    ) * inv
    col = np.clip(((sx + 1.0) * 0.5 * size).astype(int), 0, size - 1)
    row = np.clip(((sy + 1.0) * 0.5 * size).astype(int), 0, size - 1)
    return faces[face, row, col].reshape(*directions.shape[:-1], faces.shape[-1])


def equirect_directions(width: int, height: int) -> np.ndarray:
    """Direction ``(height, width, 3)`` of each pixel centre, rows bottom to top, in
    Blender's Environment Texture mapping (``u = 0.5 − atan2(y, x) / 2π``,
    ``v = 0.5 + asin(z) / π``; checked in Blender 5.3)."""
    u = (np.arange(width) + 0.5) / width
    v = (np.arange(height) + 0.5) / height
    azimuth = (0.5 - u) * 2.0 * math.pi
    elevation = (v - 0.5) * math.pi
    cos_e = np.cos(elevation)[:, None]
    return np.stack(
        [cos_e * np.cos(azimuth)[None, :], cos_e * np.sin(azimuth)[None, :],
         np.broadcast_to(np.sin(elevation)[:, None], (height, width))],
        axis=-1,
    )


def cube_to_equirect(faces: np.ndarray, width: int, height: int, convention: str) -> np.ndarray:
    """The cube as an equirectangular image ``(height, width, 3)`` indexed by probe-frame
    direction, rows bottom to top (Blender ``Image.pixels`` order).

    Each pixel is the solid-angle-weighted mean of the texels whose direction falls in it,
    so the image keeps the cube's integral (its Lambert convolution, the diffuse cube) at
    any resolution; a pixel no texel reaches takes the nearest texel."""
    cube_from_probe = np.array(CUBE_FROM_PROBE[convention], dtype=np.float64)
    size = faces.shape[1]
    directions, solid_angle = cube_texel_directions(size)
    # p = M^T c (M is orthonormal).
    probe_dirs = directions.reshape(-1, 3) @ cube_from_probe
    u = 0.5 - np.arctan2(probe_dirs[:, 1], probe_dirs[:, 0]) / (2.0 * math.pi)
    v = 0.5 + np.arcsin(np.clip(probe_dirs[:, 2], -1.0, 1.0)) / math.pi
    col = np.clip((u * width).astype(int), 0, width - 1)
    row = np.clip((v * height).astype(int), 0, height - 1)
    index = row * width + col
    weight = solid_angle.reshape(-1)
    channels = faces.shape[-1]
    texels = faces.reshape(-1, channels).astype(np.float64)
    total = np.bincount(index, weights=weight, minlength=width * height)
    out = np.stack(
        [np.bincount(index, weights=weight * texels[:, ch], minlength=width * height) for ch in range(channels)],
        axis=-1,
    )
    empty = total <= 0.0
    out[~empty] /= total[~empty, None]
    if empty.any():
        pixel_dirs = equirect_directions(width, height).reshape(-1, 3)[empty] @ cube_from_probe.T
        out[empty] = sample_cube_nearest(faces, pixel_dirs)
    return out.reshape(height, width, channels)


def box_world_aabb(world: Sequence[Sequence[float]], size: Sequence[float]) -> tuple[np.ndarray, np.ndarray]:
    """World AABB of a box of full edge lengths ``size`` centred on the frame ``world`` (4x4 rows)."""
    matrix = np.asarray(world, dtype=np.float64)
    half = np.asarray(size, dtype=np.float64) * 0.5
    signs = np.array([[sx, sy, sz] for sx in (-1, 1) for sy in (-1, 1) for sz in (-1, 1)], dtype=np.float64)
    corners = (signs * half) @ matrix[:3, :3].T + matrix[:3, 3]
    return corners.min(axis=0), corners.max(axis=0)


def aabbs_overlap(a_min: Sequence[float], a_max: Sequence[float], b_min: Sequence[float], b_max: Sequence[float]) -> bool:
    return all(a_min[i] <= b_max[i] and b_min[i] <= a_max[i] for i in range(3))


def aabb_inside(a_min: Sequence[float], a_max: Sequence[float], b_min: Sequence[float], b_max: Sequence[float]) -> bool:
    """True when box ``a`` lies wholly inside box ``b`` (faces may touch)."""
    return all(b_min[i] <= a_min[i] and a_max[i] <= b_max[i] for i in range(3))


#: ``MapCubeToSphere`` (ShadeLib): ``s = c · sqrt(1 − ½b − ½c' + k·b·c')`` with ``b, c'`` the
#: squares of the other two components, ``k`` this constant.
CUBE_TO_SPHERE_CROSS = 0.333


def probe_attenuation(cube: Any, falloff_max: float) -> np.ndarray:
    """Engine weight of a probe at box coordinates ``cube`` (``(..., 3)``, the box faces at ±1).

    ``TiledLight_ProcessEnvProbe``: zero outside the box (``MaxCmp(|c|) <= 1``), else
    ``GetAttenuation(MapCubeToSphere(c), 1, true, falloffMax)`` = ``smoothstep(saturate((1 − |s|²) /
    falloffMax))``. A ``falloff_max`` of 0 gives 1 inside (HLSL ``x / 0`` saturates to 1)."""
    c = np.asarray(cube, dtype=np.float64)
    c2 = c * c
    b, d = np.roll(c2, -1, axis=-1), np.roll(c2, -2, axis=-1)  # .yzx, .zxy
    s2 = np.sum(c2 * (1.0 - 0.5 * b - 0.5 * d + CUBE_TO_SPHERE_CROSS * b * d), axis=-1)
    f = np.clip(1.0 - s2, 0.0, 1.0)
    if falloff_max > 0.0:
        x = np.clip(f / falloff_max, 0.0, 1.0)
        f = x * x * (3.0 - 2.0 * x)
    else:
        f = (f > 0.0).astype(np.float64)
    return np.where(np.max(np.abs(c), axis=-1) <= 1.0, f, 0.0)


def blend_weights(attenuations: Sequence[Any]) -> list[np.ndarray]:
    """Weight of each probe, in engine order: ``w_k = (1 − Σ_{j<k} w_j) · a_k``
    (``probeWeightSum``; the alpha factor ``attenuationParams.z`` is taken as 1)."""
    total = 0.0
    weights = []
    for attenuation in attenuations:
        weight = (1.0 - total) * np.asarray(attenuation, dtype=np.float64)
        weights.append(weight)
        total = total + weight
    return weights


#: Scale on ``saturate(ray · L)`` that stands for ``NdotL`` in a probe box (WOR-1859): the box
#: hit has the ray, not the normal of the surface that cast it. Over cosine-distributed diffuse
#: rays ``max(0, ω·n)`` averages 2/3, so ``3/2`` gives ``NdotL`` back for a light along the
#: normal. Hyun cockpit, 2304 pixels: est/true gain median 1.08 (p10 0.98, p90 1.49); taking
#: ``NdotL = 1`` instead gave 1.46 (p90 2.75).
AMBIENT_RAY_DIRECTION_SCALE = 1.5


def ambient_light_gain(colour: Sequence[float], radius: float, distance: float, dir_factor: float) -> np.ndarray:
    """Factor of an engine Ambient light on the probe term (``ambientAcc`` and ``specularAcc``).

    ``TiledLight_ProcessLight`` (``isAmbient``): attenuation ``w = GetAttenuation(d / R)² =
    saturate(1 − (d/R)²)²``; ``TiledLight_LightCallback_Forward``: ``lerp(1, C, w · dirFactor)``,
    ``dirFactor = C > 1 ? NdotL : 1`` per channel. ``colour`` is ``C`` (state colour ×
    ``intensity_raw``), ``dir_factor`` the ``NdotL`` used."""
    c = np.asarray(colour, dtype=np.float64)
    w = max(0.0, 1.0 - (float(distance) / float(radius)) ** 2) ** 2
    t = w * np.where(c > 1.0, float(dir_factor), 1.0)
    return 1.0 + (c - 1.0) * t


def ambient_light_reaches_box(position: Sequence[float], radius: float, low: Sequence[float], high: Sequence[float]) -> bool:
    """Whether the light's sphere can reach the box's world AABB (its gain is 1 past ``radius``)."""
    p = np.asarray(position, dtype=np.float64)
    return aabbs_overlap(p - radius, p + radius, low, high)


def probe_order_key(probe: Any) -> tuple[bool, float, float]:
    """Engine order of the probe loop (the first takes the most weight).

    A ``global`` probe comes last: ``TiledLight_MainLoop`` runs it after every local probe
    (``TILEDLIGHT_TYPE_GLOBAL_PROBE``), with the weight they left. Local probes: higher
    ``sort_priority`` first, then the smaller box. That order is set on the CPU, not in the
    shader cache; this is CryEngine's tiled-shading rule (priority, then radius), with the
    box's half diagonal as its radius."""
    half = np.asarray(probe.box_size_m, dtype=np.float64) * 0.5
    return (bool(probe.is_global), -float(probe.sort_priority), float(np.linalg.norm(half)))
