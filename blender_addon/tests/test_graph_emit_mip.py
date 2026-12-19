"""The mip chain and the mip group of a ``sample_level`` read (WOR-2664).

The game samples the HairPBR card opacity map at the GPU's mip level; Cycles samples
level 0 only. ``mip_chain.box_mips`` makes the levels (the game's own mips are the 2x2
box filter of level 0) and ``graph_emit_mip.ensure_mip_group`` mixes the two nearest
levels of the footprint level of the graph, as trilinear filtering does.
"""

from __future__ import annotations

import math
import types
import unittest

import numpy as np

import fake_nodes
fake_nodes.install()
from starbreaker_addon.runtime.mip_chain import box_mips, footprint_to_image_level, mip_count  # noqa: E402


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


class FakeImage:
    """A ``bpy.types.Image`` with what the mip group reads and writes."""

    def __init__(self, name: str, width: int, height: int, alpha: bool = True, float_buffer: bool = False) -> None:
        self.name, self.size, self.channels, self.is_float = name, (width, height), 4, float_buffer
        self.colorspace_settings = types.SimpleNamespace(name="Non-Color")
        self.alpha_mode, self.packed = "STRAIGHT", False
        self.store = np.zeros(width * height * 4, dtype=np.float32)
        self.pixels = types.SimpleNamespace(foreach_get=self._get, foreach_set=self._set)
        self.props: dict = {}

    def _get(self, out: np.ndarray) -> None:
        out[:] = self.store

    def _set(self, values: np.ndarray) -> None:
        self.store[:] = values

    def pack(self) -> None:
        self.packed = True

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
                self.assertAlmostEqual(color[0], red, places=6)
        _, alpha = self.sample(tree, (0.9, 0.1, 0.0), 0.0)
        self.assertAlmostEqual(alpha, 0.5, places=6)  # the mean of the four columns

    def test_the_mip_images_are_packed_copies_with_the_colour_settings_of_the_image(self) -> None:
        self.ensure(self.image)
        mips = list(self.bpy.data.images)
        self.assertEqual([(m.name, m.size) for m in mips], [("map mip1", (2, 2)), ("map mip2", (1, 1))])
        for mip in mips:
            self.assertTrue(mip.packed)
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
