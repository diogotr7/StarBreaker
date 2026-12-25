"""The mip chain and the mip group of a ``sample_level`` read (WOR-2664).

The game samples the HairPBR card opacity map at the GPU's mip level; Cycles samples
level 0 only. ``mip_chain.box_mips`` makes the levels (the game's own mips are the 2x2
box filter of level 0) and ``graph_emit_mip.ensure_mip_group`` mixes the two nearest
levels of the footprint level of the graph, as trilinear filtering does.
"""

from __future__ import annotations

import math
import struct
import types
import unittest
import zlib

import numpy as np

import fake_nodes
fake_nodes.install()
from starbreaker_addon.runtime.mip_chain import box_mips, footprint_to_image_level, mip_count, mip_pngs, stored_png  # noqa: E402


class MipChainTests(unittest.TestCase):
    def test_each_level_is_the_box_filter_of_the_one_before(self) -> None:
        pixels = np.arange(4 * 4 * 2, dtype=np.float32).reshape(4, 4, 2)
        levels = box_mips(pixels)
        self.assertEqual([level.shape for level in levels], [(2, 2, 2), (1, 1, 2)])
        np.testing.assert_allclose(levels[0][0, 0], pixels[:2, :2].reshape(-1, 2).mean(axis=0))
        np.testing.assert_allclose(levels[1][0, 0], pixels.reshape(-1, 2).mean(axis=0))

    def test_a_short_side_stays_one_texel_and_an_odd_side_drops_its_last_row(self) -> None:
        self.assertEqual(mip_count(8, 2), 3)
        self.assertEqual([level.shape[:2] for level in box_mips(np.zeros((2, 8, 1)))], [(1, 4), (1, 2), (1, 1)])
        self.assertEqual([level.shape[:2] for level in box_mips(np.zeros((5, 5, 1)))], [(2, 2), (1, 1)])

    def test_the_footprint_level_is_relative_to_a_texture_one_texel_wide(self) -> None:
        self.assertEqual(footprint_to_image_level(-10.0, 4096), 2.0)
        self.assertEqual(footprint_to_image_level(-10.0, 1024), 0.0)

    def test_the_levels_of_a_byte_image_are_rounded_to_the_nearest_byte(self) -> None:
        # The means are exact: 1.5 is 2, and the last level is the mean of 0, 3, 0, 4 (1.75), not of rounded levels.
        level = np.array([[0, 3, 0, 4]], dtype=np.float32).reshape(1, 4, 1) / 255.0
        pngs = mip_pngs(np.repeat(level, 4, axis=2))
        self.assertEqual([read_png(png)[..., 0].tolist() for png in pngs], [[[2, 2]], [[2]]])

    def test_the_file_of_a_level_has_its_first_row_at_the_top(self) -> None:
        # Blender's pixels start at the bottom row, a PNG file at the top row.
        texels = np.arange(3 * 2 * 4, dtype=np.uint8).reshape(3, 2, 4)
        np.testing.assert_array_equal(read_png(stored_png(texels)), texels[::-1])

    def test_a_long_file_is_cut_into_blocks_that_zlib_reads(self) -> None:
        texels = (np.arange(200 * 200 * 4) % 251).astype(np.uint8).reshape(200, 200, 4)
        np.testing.assert_array_equal(read_png(stored_png(texels)), texels[::-1])


def read_png(data: bytes) -> np.ndarray:
    """The texels of a PNG file with four byte channels and no row filter, top row first."""
    assert data[:8] == b"\x89PNG\r\n\x1a\n"
    at, chunks = 8, {}
    while at < len(data):
        size, kind = struct.unpack(">I4s", data[at:at + 8])
        body = data[at + 8:at + 8 + size]
        assert struct.unpack(">I", data[at + 8 + size:at + 12 + size]) == (zlib.crc32(kind + body),)
        chunks[kind], at = body, at + 12 + size
    width, height, *form = struct.unpack(">IIBBBBB", chunks[b"IHDR"])
    assert form == [8, 6, 0, 0, 0] and chunks[b"IEND"] == b""
    rows = np.frombuffer(zlib.decompress(chunks[b"IDAT"]), dtype=np.uint8).reshape(height, 1 + 4 * width)
    assert not rows[:, 0].any()
    return rows[:, 1:].reshape(height, width, 4)


class FakeImage:
    """A ``bpy.types.Image`` with what the mip group reads and writes."""

    def __init__(self, name: str, width: int, height: int, alpha: bool = True, float_buffer: bool = False) -> None:
        self.name, self.size, self.channels, self.is_float = name, (width, height), 4, float_buffer
        self.colorspace_settings = types.SimpleNamespace(name="Non-Color")
        self.alpha_mode, self.packed, self.source = "STRAIGHT", False, "GENERATED"
        self.store = np.zeros(width * height * 4, dtype=np.float32)
        self.pixels = types.SimpleNamespace(foreach_get=self._get, foreach_set=self._set)
        self.props: dict = {}

    def _get(self, out: np.ndarray) -> None:
        out[:] = self.store

    def _set(self, values: np.ndarray) -> None:
        self.store[:] = values

    def pack(self, data: bytes | None = None, data_len: int = 0) -> None:
        self.packed = True
        if data is not None:
            texels = read_png(data[:data_len])[::-1]
            self.size, self.store = (texels.shape[1], texels.shape[0]), texels.ravel().astype(np.float32) / 255.0

    def get(self, key, default=None):
        return self.props.get(key, default)

    def __setitem__(self, key, value) -> None:
        self.props[key] = value

    def texel(self, uv: tuple) -> tuple:
        """The stored texel under ``uv`` (closest filter, repeat), Blender's convention."""
        width, height = self.size
        x, y = int(math.floor(uv[0] * width)) % width, int(math.floor(uv[1] * height)) % height
        rgba = self.store.reshape(height, width, 4)[y, x]
        return tuple(float(c) for c in rgba[:3]), float(rgba[3])


class FakeImages(list):
    def new(self, name: str, width: int, height: int, alpha: bool = True, float_buffer: bool = False) -> FakeImage:
        image = FakeImage(name, width, height, alpha, float_buffer)
        self.append(image)
        return image


class MipGroupTests(unittest.TestCase):
    def setUp(self) -> None:
        bpy = fake_nodes.install(self)
        before = getattr(bpy.data, "images", None)
        bpy.data.images = FakeImages()
        self.addCleanup(lambda: setattr(bpy.data, "images", before) if before is not None else delattr(bpy.data, "images"))
        from starbreaker_addon.runtime.importer.graph_emit_mip import ensure_mip_group

        self.ensure, self.bpy = ensure_mip_group, bpy
        # 4 x 4: red is 1 at one texel of four (the mean of each level is 0.25), alpha is the column.
        self.image = FakeImage("map", 4, 4)
        texels = self.image.store.reshape(4, 4, 4)
        texels[0::2, 0::2, 0] = 1.0
        texels[..., 3] = np.arange(4, dtype=np.float32)[None, :] / 3.0

    def sample(self, tree, uv: tuple, level: float) -> tuple:
        """The Color and Alpha outputs of a group node of ``tree`` at ``uv`` and a footprint level."""
        outer = fake_nodes.Tree("outer")
        node = outer.nodes.new("ShaderNodeGroup")
        node.node_tree = tree
        node.inputs[0].default_value, node.inputs[1].default_value = uv, level
        context = fake_nodes.FakeContext()
        context.image = lambda image, at: image.texel(at)
        return fake_nodes.evaluate(node.outputs[0], context), fake_nodes.evaluate(node.outputs[1], context)

    def test_the_footprint_level_picks_the_box_filtered_level(self) -> None:
        tree = self.ensure(self.image)
        uv = (0.1, 0.1, 0.0)  # texel (0, 0) of level 0: red 1
        # log2(width) = 2: footprint -2 is image level 0, -1 is level 1, 0 is level 2 (one texel).
        for footprint, red in ((-2.0, 1.0), (-1.0, 0.25), (0.0, 0.25), (-1.5, 0.625), (-5.0, 1.0), (3.0, 0.25)):
            with self.subTest(footprint=footprint):
                color, _ = self.sample(tree, uv, footprint)
                self.assertAlmostEqual(color[0], red, delta=1 / 255)  # a level has bytes
        _, alpha = self.sample(tree, (0.9, 0.1, 0.0), 0.0)
        self.assertAlmostEqual(alpha, 0.5, delta=1 / 255)  # the mean of the four columns

    def test_the_mip_images_are_packed_copies_with_the_colour_settings_of_the_image(self) -> None:
        self.ensure(self.image)
        mips = list(self.bpy.data.images)
        self.assertEqual([(m.name, m.size) for m in mips], [("map mip1", (2, 2)), ("map mip2", (1, 1))])
        for mip in mips:
            self.assertEqual((mip.packed, mip.source), (True, "FILE"))
            self.assertEqual((mip.colorspace_settings.name, mip.alpha_mode), ("Non-Color", "STRAIGHT"))

    def test_one_group_for_each_image_made_once(self) -> None:
        first = self.ensure(self.image)
        self.assertIs(self.ensure(self.image), first)
        self.assertEqual(len(self.bpy.data.images), 2)
        self.assertEqual(first.name, "SB Mip map")

    def test_no_image_reads_all_channels_zero_at_every_level(self) -> None:
        tree = self.ensure(None)
        reads = [n for n in tree.nodes if n.bl_idname == "ShaderNodeTexImage"]
        self.assertEqual([n.image for n in reads], [None])


if __name__ == "__main__":
    unittest.main()
