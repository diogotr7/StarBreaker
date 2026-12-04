"""Shared roughness helpers for runtime material reconstruction.

DDNA alpha is treated as authored gloss/smoothness. The current approved VFL
hypothesis uses a perceptual invert so Blender's roughness input preserves the
correct endpoints while making the midrange rougher than a plain linear
invert.
"""

from __future__ import annotations

import math


def glossiness_to_perceptual_roughness(glossiness: float) -> float:
    """Convert a gloss/smoothness value into Blender perceptual roughness."""

    clamped = max(0.0, min(1.0, float(glossiness)))
    return math.sqrt(1.0 - clamped)


def ddna_smoothness_to_roughness(smoothness: float) -> float:
    """Map DDNA smoothness into Blender roughness.

    CryEngine docs describe ``_ddna`` alpha as gloss. The live Clipper check
    rejected a capped legacy-style remap and the user confirmed that a
    perceptual invert better matches in-game appearance:

        roughness = sqrt(1 - glossiness)
    """

    return glossiness_to_perceptual_roughness(smoothness)

