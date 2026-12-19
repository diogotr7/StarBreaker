"""``blender_scene.render_image`` follows the render rule (WOR-1317, WOR-1986), without Blender.

The picture render denoises on the GPU (OpenImageDenoise, ``denoising_use_gpu``), takes 64
samples by default and refuses more than 256. ``render_passes`` (1-sample data passes) keeps
denoise off: denoise would change the position and normal values.
"""
import sys
import types
import unittest
from types import SimpleNamespace

sys.modules.setdefault("bpy", types.ModuleType("bpy"))

from scripts.shader_compare import blender_scene  # noqa: E402
from scripts.shader_compare.camera import Camera  # noqa: E402


class _Prefs:
    """Cycles add-on preferences on a machine with no GPU (the device type cannot be set)."""
    devices = ()

    def __setattr__(self, name, value):
        raise TypeError(name)

    def get_devices(self):
        pass


def _fake_bpy():
    scene = SimpleNamespace(
        cycles=SimpleNamespace(),
        render=SimpleNamespace(image_settings=SimpleNamespace()),
        objects=[],
    )
    renders = []
    prefs = SimpleNamespace(addons={"cycles": SimpleNamespace(preferences=_Prefs())})
    bpy = SimpleNamespace(
        context=SimpleNamespace(scene=scene, preferences=prefs),
        ops=SimpleNamespace(render=SimpleNamespace(render=lambda **kw: renders.append(kw))),
    )
    return bpy, scene, renders


class RenderImageRule(unittest.TestCase):
    def setUp(self):
        self.bpy, self.scene, self.renders = _fake_bpy()
        self._saved = (blender_scene.bpy, blender_scene.use_camera)
        blender_scene.bpy = self.bpy
        blender_scene.use_camera = lambda cam: None
        self.cam = Camera([0, 0, 0], [0, 0, 0], 60.0, 64, 32)

    def tearDown(self):
        blender_scene.bpy, blender_scene.use_camera = self._saved

    def test_default_is_64_samples_with_gpu_denoise(self):
        blender_scene.render_image(self.cam, "out.png")
        cy = self.scene.cycles
        self.assertEqual(cy.samples, 64)
        self.assertTrue(cy.use_denoising)
        self.assertEqual(cy.denoiser, "OPENIMAGEDENOISE")
        self.assertTrue(cy.denoising_use_gpu)
        self.assertEqual(len(self.renders), 1)

    def test_256_is_the_cap(self):
        blender_scene.render_image(self.cam, "out.png", samples=256)
        self.assertEqual(self.scene.cycles.samples, 256)
        with self.assertRaises(ValueError):
            blender_scene.render_image(self.cam, "out.png", samples=257)
        self.assertEqual(len(self.renders), 1)  # the refused render did not run


if __name__ == "__main__":
    unittest.main()
