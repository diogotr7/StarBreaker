"""The colour encoding that the exporter writes in a texture PNG (bpy-free).

The game's resource compiler stores a colour texture as sRGB values or as
linear values, for each texture and not for each slot. The exporter writes the
stored values and marks the file: an ``sRGB`` chunk, or a ``gAMA`` chunk of 1.0
for linear values. Blender does not read these chunks, so the importer must
set the colour space of the image.
"""

from __future__ import annotations

import struct
from pathlib import Path

COLOR_SPACE_SRGB = "sRGB"
COLOR_SPACE_LINEAR = "Linear Rec.709"

_PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
_GAMMA_ONE = 100_000


def png_color_encoding(path: str | Path) -> str | None:
    """``"srgb"`` or ``"linear"``: the exporter's mark in the PNG at ``path``. ``None``: no mark."""
    try:
        with open(path, "rb") as handle:
            if handle.read(8) != _PNG_SIGNATURE:
                return None
            # The colour chunks are before the pixels (IDAT).
            while True:
                head = handle.read(8)
                if len(head) < 8:
                    return None
                (length,), kind = struct.unpack(">I", head[:4]), head[4:]
                if kind == b"sRGB":
                    return "srgb"
                if kind == b"gAMA":
                    data = handle.read(4)
                    return "linear" if len(data) == 4 and struct.unpack(">I", data)[0] == _GAMMA_ONE else None
                if kind in (b"IDAT", b"IEND"):
                    return None
                handle.seek(length + 4, 1)
    except OSError:
        return None


def color_space_for_color_image(path: str | Path) -> str:
    """The Blender colour space for a colour use of the image file at ``path``.

    A file with no mark (an export from before the mark, or not a PNG) is read as sRGB."""
    return COLOR_SPACE_LINEAR if png_color_encoding(path) == "linear" else COLOR_SPACE_SRGB
