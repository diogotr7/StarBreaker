"""The colour encoding that the exporter writes in a PNG (`runtime/image_encoding.py`)."""

from __future__ import annotations

import struct
import sys
import tempfile
import unittest
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from starbreaker_addon.runtime.image_encoding import (
    COLOR_SPACE_LINEAR,
    COLOR_SPACE_SRGB,
    color_space_for_color_image,
    png_color_encoding,
)


def _chunk(kind: bytes, data: bytes) -> bytes:
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))


def png_bytes(*color_chunks: tuple[bytes, bytes]) -> bytes:
    """A 1x1 PNG with `color_chunks` after IHDR, where the exporter puts its chunk."""
    header = _chunk(b"IHDR", struct.pack(">IIBBBBB", 1, 1, 8, 6, 0, 0, 0))
    body = _chunk(b"IDAT", zlib.compress(b"\x00\x80\x80\x80\xff")) + _chunk(b"IEND", b"")
    return b"\x89PNG\r\n\x1a\n" + header + b"".join(_chunk(k, d) for k, d in color_chunks) + body


SRGB_CHUNK = (b"sRGB", b"\x00")
LINEAR_CHUNK = (b"gAMA", struct.pack(">I", 100_000))


class PngColorEncodingTests(unittest.TestCase):
    def _encoding(self, data: bytes, name: str = "t.png") -> tuple[str | None, str]:
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / name
            path.write_bytes(data)
            return png_color_encoding(path), color_space_for_color_image(path)

    def test_an_srgb_chunk_is_srgb(self) -> None:
        self.assertEqual(self._encoding(png_bytes(SRGB_CHUNK)), ("srgb", COLOR_SPACE_SRGB))

    def test_a_gamma_of_one_is_linear(self) -> None:
        self.assertEqual(self._encoding(png_bytes(LINEAR_CHUNK)), ("linear", COLOR_SPACE_LINEAR))

    def test_a_chunk_after_another_chunk_is_found(self) -> None:
        self.assertEqual(self._encoding(png_bytes((b"tEXt", b"a\x00b"), LINEAR_CHUNK))[0], "linear")

    def test_another_gamma_is_not_linear(self) -> None:
        # 45455 is the gamma of an sRGB display: not the exporter's mark for linear values.
        self.assertEqual(self._encoding(png_bytes((b"gAMA", struct.pack(">I", 45_455)))), (None, COLOR_SPACE_SRGB))

    def test_a_png_with_no_mark_keeps_the_srgb_reading(self) -> None:
        # An export from before the exporter wrote the mark.
        self.assertEqual(self._encoding(png_bytes()), (None, COLOR_SPACE_SRGB))

    def test_a_file_that_is_not_a_png_has_no_mark(self) -> None:
        self.assertEqual(self._encoding(b"not a png"), (None, COLOR_SPACE_SRGB))
        self.assertEqual(self._encoding(png_bytes(LINEAR_CHUNK)[:30]), (None, COLOR_SPACE_SRGB))
        self.assertIsNone(png_color_encoding(Path("no such file.png")))


if __name__ == "__main__":
    unittest.main()
