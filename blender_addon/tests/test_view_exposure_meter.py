"""The meter render is small and cheap whatever the scene is set to (WOR-2602), with a stub bpy.

An imported scene renders 512 samples; the Auto Exposure button and a System Sky choice ran
the meter at those settings, with a Rendered viewport still holding the scene on the GPU
("System is out of GPU memory"). ``meter_render`` bounds the size and samples, keeps the
device data between settle passes, pauses Rendered viewports, and puts it all back.
"""

import sys
from types import SimpleNamespace
import unittest

from test_system_sky_exposure import VE


def _space(shading):
    return SimpleNamespace(type="VIEW_3D", shading=SimpleNamespace(type=shading))


def _scene(width=1920, height=1080):
    render = SimpleNamespace(resolution_x=width, resolution_y=height, resolution_percentage=100,
                             use_persistent_data=False)
    cycles = SimpleNamespace(samples=512, use_denoising=False, denoiser="OPTIX", denoising_use_gpu=False)
    return SimpleNamespace(render=render, cycles=cycles)


class MeterRenderTests(unittest.TestCase):
    def setUp(self):
        self.rendered, self.solid = _space("RENDERED"), _space("SOLID")
        area = SimpleNamespace(type="VIEW_3D", spaces=[self.rendered, self.solid])
        window = SimpleNamespace(screen=SimpleNamespace(areas=[area]))
        bpy = sys.modules["bpy"]
        self._saved = getattr(bpy, "context", None)
        bpy.context = SimpleNamespace(window_manager=SimpleNamespace(windows=[window]))

    def tearDown(self):
        sys.modules["bpy"].context = self._saved

    def test_meter_settings_are_bounded_and_put_back(self):
        scene = _scene()
        with VE.meter_render(scene):
            render, cycles = scene.render, scene.cycles
            pixels = max(render.resolution_x, render.resolution_y) * render.resolution_percentage / 100
            self.assertLessEqual(pixels, VE.METER_LONG_SIDE)
            self.assertEqual(cycles.samples, VE.METER_SAMPLES)
            self.assertLessEqual(VE.METER_SAMPLES, 64)
            self.assertTrue(cycles.use_denoising and cycles.denoising_use_gpu)
            self.assertTrue(render.use_persistent_data, "settle passes reuse one upload")
            self.assertEqual((self.rendered.shading.type, self.solid.shading.type), ("SOLID", "SOLID"))
        self.assertEqual((scene.render.resolution_percentage, scene.render.use_persistent_data), (100, False))
        self.assertEqual((scene.cycles.samples, scene.cycles.use_denoising, scene.cycles.denoiser,
                          scene.cycles.denoising_use_gpu), (512, False, "OPTIX", False))
        self.assertEqual((self.rendered.shading.type, self.solid.shading.type), ("RENDERED", "SOLID"))

    def test_settings_are_put_back_when_the_render_fails(self):
        scene = _scene()
        with self.assertRaises(RuntimeError):
            with VE.meter_render(scene):
                raise RuntimeError("System is out of GPU memory")
        self.assertEqual((scene.cycles.samples, scene.render.resolution_percentage), (512, 100))
        self.assertEqual(self.rendered.shading.type, "RENDERED")

    def test_a_small_render_is_not_made_larger(self):
        self.assertEqual(VE.meter_percentage(96, 54), 100)
        self.assertEqual(VE.meter_percentage(3840, 2160), 6)


if __name__ == "__main__":
    unittest.main()
