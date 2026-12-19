"""The mip chain of an image, for a ``sample_level`` read (bpy-free, WOR-2664).

A ``sample_level`` read gives the detail level of the GPU's mip selection
(``docs/shader-graph-contract.md``, section "sample_level"). Cycles samples
level 0 only, so the add-on makes the other levels itself
(``importer/graph_emit_mip.py``) and mixes the two nearest, as a GPU does with
trilinear filtering.

``box_mips`` makes each level from the one before it with a 2x2 box filter.
That is how the game's own files were made: the mips of the HairPBR card
opacity map (``hair_texture_01_opac.dds``, 4096 x 4096, 11 levels) are the box
filter of level 0 to within the BC compression noise (levels 1 to 4: mean
absolute difference 0.0024 to 0.0030, correlation 0.999 or more; WOR-2664).
The filter works on the stored values, as the file's own mips do.

``footprint_to_image_level`` turns the footprint level of the graph (relative
to a texture one texel wide) into a level of the image that the add-on has.
"""

from __future__ import annotations

import math

import numpy as np


def mip_count(width: int, height: int) -> int:
    """The number of levels below level 0, down to one texel on the long side."""
    return int(math.floor(math.log2(max(width, height))))


def box_mips(pixels: np.ndarray) -> list[np.ndarray]:
    """Levels 1 to ``mip_count`` of ``pixels`` (height x width x channels).

    A side of one texel stays one texel. A side with an odd count drops its last
    row or column, as a floor division of the size does."""
    levels = []
    level = np.asarray(pixels, dtype=np.float32)
    for _ in range(mip_count(level.shape[1], level.shape[0])):
        height, width = level.shape[:2]
        if height > 1:
            level = 0.5 * (level[0 : height // 2 * 2 : 2] + level[1 : height // 2 * 2 : 2])
        if width > 1:
            level = 0.5 * (level[:, 0 : width // 2 * 2 : 2] + level[:, 1 : width // 2 * 2 : 2])
        levels.append(level)
    return levels


def footprint_to_image_level(footprint: float, width: int) -> float:
    """The level of an image ``width`` texels wide for a footprint level (no clamp)."""
    return footprint + math.log2(width)
