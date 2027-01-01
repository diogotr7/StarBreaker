"""bpy-free: the EV compensation a game screenshot implies (WOR-1452).

The game exposes a frame so that its metered log luminance lands on
``log2(0.18) + evComp`` (``docs/game-tone-map-and-exposure.md``, "Auto-exposure"):
``exposure = 0.18 / 2^(logMetered - evComp)``, so metering the *exposed* frame gives
``logMetered + log2(exposure) = log2(0.18) + evComp``. A screenshot is the exposed frame
after the tone map, so undoing ``ToSRGB`` and the shoulder (``game_tonemap.py``) and
metering the result with the engine's histogram (``auto_exposure.py``) gives the frame's
``evComp`` without knowing its scene luminance. The scene EV (the curve's x) has to come
from a render of the same view (``render_shots.py`` records it).

Approximations: the shoulder's desaturation term is not undone (weak below the shoulder);
8-bit black (sRGB 0) is read as half a code step, not as zero; a channel at 255 is read as
254.5 (the shoulder is not invertible at 1.0). Bloom, flares and UI in the screenshot are
metered as scene light.

    uv run python blender_addon/scripts/shader_compare/game_meter.py shot.png [--fov 70]
"""

from __future__ import annotations

import argparse
import json
import math
import sys
from pathlib import Path

import numpy as np

# bpy-free module, imported past the add-on package (whose __init__ needs bpy)
sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "starbreaker_addon" / "runtime"))
from auto_exposure import COMPARE_4_10_PARAMS, MIDDLE_GREY, auto_exposure  # noqa: E402

SHOULDER_START = 0.5  # game_tonemap.SHOULDER_START (SDR: L = 1, ks = 0.5)


def srgb_to_linear(x: np.ndarray) -> np.ndarray:
    """Inverse of ``common.ToSRGB``."""
    return np.where(x <= 0.04045, x / 12.92, ((x + 0.055) / 1.055) ** 2.4)


def undo_shoulder(rgb: np.ndarray) -> np.ndarray:
    """Inverse of the max-channel curve of ``HuePreservingShoulder`` (toe 0, SDR)."""
    m_out = np.maximum(rgb.max(axis=-1), 1e-12)
    m_in = np.where(
        m_out < SHOULDER_START,
        m_out,
        SHOULDER_START - SHOULDER_START * np.log(np.maximum(2.0 - 2.0 * m_out, 1e-12)),
    )
    return rgb * (m_in / m_out)[..., None]


def display_linear(code: np.ndarray) -> np.ndarray:
    """8-bit sRGB codes (H, W, 3) -> exposed scene colour (before the tone map)."""
    code = np.clip(code.astype(np.float64), 0.5, 254.5)
    return undo_shoulder(srgb_to_linear(code / 255.0))


def implied_ev_compensation(code: np.ndarray, fov_deg: float) -> dict:
    """Meter an exposed screenshot; ``ev_compensation`` is what the game applied."""
    m = auto_exposure(display_linear(code), fov_deg, COMPARE_4_10_PARAMS)
    return {
        "log_lum_exposed": round(m.log_lum_metered, 4),
        "ev_compensation": round(m.log_lum_metered - math.log2(MIDDLE_GREY), 4),
        "fov_deg": fov_deg,
    }


def load_png(path: Path) -> np.ndarray:
    from PIL import Image

    return np.asarray(Image.open(path).convert("RGB"))


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("png", nargs="+", type=Path)
    ap.add_argument("--fov", type=float, default=70.0, help="horizontal FOV of the screenshots (deg)")
    args = ap.parse_args()
    out = {p.name: implied_ev_compensation(load_png(p), args.fov) for p in args.png}
    print(json.dumps(out, indent=2))


if __name__ == "__main__":
    main()
