from __future__ import annotations

from pathlib import Path
import sys
import types
import unittest
from unittest.mock import Mock, patch


ADDON_ROOT = Path(__file__).resolve().parents[1]

sys.path.insert(0, str(ADDON_ROOT))


if "starbreaker_addon" not in sys.modules:
    package = types.ModuleType("starbreaker_addon")
    package.__path__ = [str(ADDON_ROOT / "starbreaker_addon")]
    sys.modules["starbreaker_addon"] = package

if "starbreaker_addon.runtime" not in sys.modules:
    runtime_package = types.ModuleType("starbreaker_addon.runtime")
    runtime_package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime")]
    sys.modules["starbreaker_addon.runtime"] = runtime_package

if "mathutils" not in sys.modules:
    mathutils = types.ModuleType("mathutils")

    class Matrix(tuple):
        def __new__(cls, rows):
            return tuple.__new__(cls, rows)

        def inverted(self):
            return self

    class Quaternion(tuple):
        def __new__(cls, values):
            return tuple.__new__(cls, values)

    class Euler(tuple):
        def __new__(cls, values, order='XYZ'):
            return tuple.__new__(cls, values)

    mathutils.Matrix = Matrix
    mathutils.Quaternion = Quaternion
    mathutils.Euler = Euler
    sys.modules["mathutils"] = mathutils

if "bpy" not in sys.modules:
    bpy = types.ModuleType("bpy")
    bpy.types = types.SimpleNamespace(Nodes=object, NodeLinks=object, Node=object)
    bpy.data = types.SimpleNamespace(node_groups=[], images=[], materials=None)
    sys.modules["bpy"] = bpy

if "numpy" not in sys.modules:
    numpy = types.ModuleType("numpy")
    numpy.float32 = float
    numpy.empty = lambda length, dtype=None: [0.0] * length
    sys.modules["numpy"] = numpy


from starbreaker_addon.runtime.importer import builders
from starbreaker_addon.runtime.importer.builders import (
    _clamp_unit_float,
    _height_image_background_bias,
)
from starbreaker_addon.runtime.importer.layers import (_stencil_override_selection)
from starbreaker_addon.runtime.importer.materials import _texture_reference_uses_packed_roughness_green


class LayerDetailTests(unittest.TestCase):
    def test_single_tint_override_selects_requested_slot(self) -> None:
        tint, specular, color_enable, tone_mode = _stencil_override_selection(
            2.0,
            is_virtual=False,
            tint_1=(1.0, 0.0, 0.0),
            tint_2=(0.0, 1.0, 0.0),
            tint_3=(0.0, 0.0, 1.0),
            specular_1=None,
            specular_2=(0.2, 0.2, 0.2),
            specular_3=None,
            stencil_glossiness=0.5,
        )
        self.assertEqual(tint, (0.0, 1.0, 0.0))
        self.assertEqual(specular, (0.2, 0.2, 0.2))
        self.assertEqual(color_enable, 1.0)
        self.assertEqual(tone_mode, 0.0)

    def test_neutral_non_virtual_override_can_disable_diffuse_color(self) -> None:
        tint, specular, color_enable, tone_mode = _stencil_override_selection(
            2.0,
            is_virtual=False,
            tint_1=(1.0, 1.0, 1.0),
            tint_2=(1.0, 1.0, 1.0),
            tint_3=(1.0, 1.0, 1.0),
            specular_1=None,
            specular_2=None,
            specular_3=None,
            stencil_glossiness=None,
        )
        self.assertEqual(tint, (1.0, 1.0, 1.0))
        self.assertIsNone(specular)
        self.assertEqual(color_enable, 0.0)
        self.assertEqual(tone_mode, 1.0)

    def test_virtual_override_keeps_diffuse_color_enabled(self) -> None:
        tint, specular, color_enable, tone_mode = _stencil_override_selection(
            2.0,
            is_virtual=True,
            tint_1=(1.0, 1.0, 1.0),
            tint_2=(1.0, 1.0, 1.0),
            tint_3=(1.0, 1.0, 1.0),
            specular_1=None,
            specular_2=None,
            specular_3=None,
            stencil_glossiness=None,
        )
        self.assertEqual(tint, (1.0, 1.0, 1.0))
        self.assertIsNone(specular)
        self.assertEqual(color_enable, 1.0)
        self.assertEqual(tone_mode, 0.0)

    def test_clamp_unit_float(self) -> None:
        self.assertEqual(_clamp_unit_float(-0.5), 0.0)
        self.assertEqual(_clamp_unit_float(0.25), 0.25)
        self.assertEqual(_clamp_unit_float(2.0), 1.0)

    def test_packed_mr_roughness_reference_uses_green_channel(self) -> None:
        roughness_texture = types.SimpleNamespace(
            role="roughness",
            packed_texture_format="gltf_metallic_roughness",
            value_channel="g",
        )
        smoothness_texture = types.SimpleNamespace(
            role="normal_gloss",
            packed_texture_format=None,
            value_channel=None,
        )
        grayscale_roughness = types.SimpleNamespace(
            role="roughness",
            packed_texture_format="roughness_grayscale",
            value_channel="r",
        )

        self.assertTrue(_texture_reference_uses_packed_roughness_green(roughness_texture))
        self.assertFalse(_texture_reference_uses_packed_roughness_green(smoothness_texture))
        self.assertFalse(_texture_reference_uses_packed_roughness_green(grayscale_roughness))


class PomBiasSliceTests(unittest.TestCase):
    class _SliceGuardImage:
        """pixels[:] raises; only pixels[0:4] is allowed — proves the fix
        reads four floats, not the whole buffer."""

        def __init__(self, head):
            self._head = list(head)  # four RGBA floats

        @property
        def pixels(self):
            return self

        def __getitem__(self, key):
            if key == slice(0, 4):
                return self._head
            raise AssertionError(
                f"POM bias must read pixels[0:4], not {key!r}"
            )

        def get(self, key):  # cache lookup at top of the fn
            return None

        def __setitem__(self, key, value):  # cache write at the end
            pass

    def test_fallback_reads_only_first_pixel(self) -> None:
        # No .filepath → the temp-load branch is skipped, exercising the
        # image.pixels fallback (builders.py:333).
        image = self._SliceGuardImage([0.2, 0.4, 0.6, 1.0])
        bias = _height_image_background_bias(image)
        self.assertIsNotNone(bias)
        self.assertAlmostEqual(
            bias, 0.299 * 0.2 + 0.587 * 0.4 + 0.114 * 0.6, places=6
        )

    class _UnreadableImage(dict):
        filepath = "height.png"

        @property
        def pixels(self):
            raise RuntimeError("buffer evicted")

    class _PomNode(dict):
        bl_idname = "ShaderNodeGroup"

    def test_deferred_pass_retries_shared_unreadable_image_once(self) -> None:
        cache_key = "starbreaker_pom_bg_bias"
        for legacy_cache in (False, True):
            with self.subTest(legacy_cache=legacy_cache):
                image = self._UnreadableImage()
                if legacy_cache:
                    image[cache_key] = -1.0
                load = Mock(side_effect=RuntimeError("image unavailable"))
                images = types.SimpleNamespace(
                    load=load, remove=Mock(), get={"height": image}.get,
                )
                materials = []
                bpy = types.SimpleNamespace(
                    path=types.SimpleNamespace(abspath=str),
                    data=types.SimpleNamespace(materials=materials, images=images),
                )
                importer = builders.BuildersMixin()
                height_node = types.SimpleNamespace(image=image)
                nodes = []
                with patch.object(builders, "bpy", bpy):
                    for _ in range(3):
                        bias = importer._resolve_parallax_bias(None, height_node)
                        self.assertEqual(bias, 0.5)
                        node = self._PomNode(sb_pom_height_image="height")
                        node.inputs = {"Bias": types.SimpleNamespace(default_value=bias)}
                        nodes.append(node)
                        tree = types.SimpleNamespace(nodes=[node])
                        materials.append(types.SimpleNamespace(node_tree=tree))
                    self.assertEqual(load.call_count, 0 if legacy_cache else 1)

                    load.reset_mock(side_effect=True)
                    load.return_value = types.SimpleNamespace(pixels=[0.25, 0.25, 0.25, 1.0])
                    importer._apply_deferred_pom_background_bias()
                    load.assert_called_once_with(image.filepath, check_existing=False)
                    images.remove.assert_called_once_with(load.return_value)

                    for node in nodes:
                        self.assertAlmostEqual(node.inputs["Bias"].default_value, 0.25)
                        self.assertNotIn("sb_pom_height_image", node)
                    self.assertAlmostEqual(importer._resolve_parallax_bias(None, height_node), 0.25)
                    self.assertEqual(load.call_count, 1)


if __name__ == "__main__":
    unittest.main()
