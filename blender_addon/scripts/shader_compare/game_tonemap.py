"""bpy-free: Star Engine's SDR display mapping, for a linear render (numpy).

The final pass of the game (``docs/game-tone-map-and-exposure.md``, WOR-1319):
``out = ToSRGB(saturate(HuePreservingShoulder(c * exposure, maxNits=80, refWhite=1, toe)))``.

``exposure`` comes from ``starbreaker_addon/runtime/auto_exposure.py`` (the engine's metering, WOR-1389) or is
given. The toe is an engine CPU constant, not in the game data: 0 (an exactly linear
toe) unless a shot shows otherwise.
"""

from __future__ import annotations

import numpy as np

SHOULDER_START = 0.5  # ks = L - 0.5 with L = (maxNits / refWhite) / 80 = 1 for SDR
DESATURATION_OFFSET = 0.2  # (L - 0.2) in the desaturation weight


def _smoothstep(edge0: float, edge1: float, x: np.ndarray) -> np.ndarray:
    t = np.clip((x - edge0) / (edge1 - edge0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def _lerp(a, b, t):
    return a + (b - a) * t


def hue_preserving_shoulder(rgb: np.ndarray, toe_scale: float = 0.0) -> np.ndarray:
    """``Tonemapping.HuePreservingShoulder(col, 80, 1, toe_scale)`` on an (..., 3) array."""
    lum = 1.0
    m = np.maximum(rgb.max(axis=-1), 1e-6)
    ratio = rgb / m[..., None]
    ks = lum - SHOULDER_START
    toe = _lerp(m ** (1.0 + 0.1 * toe_scale), m, _smoothstep(0.0, 0.15, m))
    shoulder = ks + (lum - ks) * (1.0 - np.exp(-(m - ks) / (lum - ks)))
    mapped = np.where(m < ks, toe, shoulder)

    sat = lambda x: np.clip(x, 0.0, 1.0)  # noqa: E731
    e = np.full(rgb.shape, 3.0)
    warm = sat(np.maximum(ratio[..., 0], ratio[..., 1]) - 3.0 * ratio[..., 2])[..., None]
    e[..., :2] = _lerp(e[..., :2], np.array([2.0, 2.2]), warm)
    blue = sat(ratio[..., 2] - np.maximum(3.0 * ratio[..., 0], ratio[..., 1]))[..., None]
    e[..., :2] = _lerp(e[..., :2], np.array([5.0, 2.0]), blue)
    avg = rgb.mean(axis=-1)[..., None]
    weight = (avg / ((lum - DESATURATION_OFFSET) + avg)) ** e
    ratio = _lerp(ratio, 1.0, weight)
    return mapped[..., None] * ratio


def to_srgb(x: np.ndarray) -> np.ndarray:
    """``common.ToSRGB``: the piecewise sRGB encode."""
    return np.where(x < 0.0031308, 12.92 * x, 1.055 * np.power(np.maximum(x, 0.0), 1.0 / 2.4) - 0.055)


def display_map(linear_rgb: np.ndarray, exposure: float = 1.0, toe_scale: float = 0.0) -> np.ndarray:
    """Linear scene colour (..., 3) -> display values in [0, 1], as the game's SDR output."""
    c = np.maximum(linear_rgb * exposure, 0.0)
    return to_srgb(np.clip(hue_preserving_shoulder(c, toe_scale), 0.0, 1.0))
