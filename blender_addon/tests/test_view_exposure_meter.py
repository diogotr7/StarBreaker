"""The meter render is small and cheap whatever the scene is set to (WOR-2602), with a stub bpy.

An imported scene renders 512 samples; the Auto Exposure button (and, before WOR-2621, a
System Sky choice) ran the meter at those settings, with a Rendered viewport still holding the scene on the GPU
("System is out of GPU memory"). ``meter_render`` bounds the size and samples, keeps the
device data between settle passes, pauses Rendered viewports, and puts it all back.
"""

from contextlib import nullcontext
import importlib
from pathlib import Path
import sys
from types import ModuleType, SimpleNamespace
import unittest
from unittest import mock

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
PKG = "sb_view_exposure_meter_addon"


def _load():
    addon = ModuleType(PKG)
    addon.__path__ = [str(ADDON)]
    runtime = ModuleType(PKG + ".runtime")  # skip runtime/__init__ (bpy-heavy)
    runtime.__path__ = [str(ADDON / "runtime")]
    sys.modules[PKG] = addon
    sys.modules[runtime.__name__] = runtime
    sys.modules.setdefault("bpy", ModuleType("bpy"))
    if "mathutils" not in sys.modules:  # runtime/constants builds two axis constants
        mathutils = ModuleType("mathutils")
        mathutils.Matrix = type("Matrix", (tuple,), {"inverted": lambda self: self})
        mathutils.Quaternion = tuple
        sys.modules["mathutils"] = mathutils
    return importlib.import_module(PKG + ".runtime.view_exposure")


VE = _load()


def _space(shading):
    return SimpleNamespace(type="VIEW_3D", shading=SimpleNamespace(type=shading))


def _scene(width=1920, height=1080):
    render = SimpleNamespace(resolution_x=width, resolution_y=height, resolution_percentage=100,
                             use_persistent_data=False, use_compositing=True)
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
            self.assertFalse(render.use_compositing, "the meter reads the light, not the picture of a display")
            self.assertTrue(render.use_persistent_data, "settle passes reuse one upload")
            self.assertEqual((self.rendered.shading.type, self.solid.shading.type), ("SOLID", "SOLID"))
        self.assertEqual((scene.render.resolution_percentage, scene.render.use_persistent_data), (100, False))
        self.assertTrue(scene.render.use_compositing)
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


class ExposureStateTests(unittest.TestCase):
    def test_the_screens_get_the_mean_of_the_picture_not_the_metered_value(self):
        # ExposureState.logLumAvg is the picture alone; logLumMetered is one stop above it (WOR-5008).
        metering = SimpleNamespace(adapted_luminance=0.5, log_lum_avg=-8.0, log_lum_metered=-7.0)
        with mock.patch.object(VE, "meter_render", lambda scene: nullcontext()), \
                mock.patch.object(VE, "meter_scene", return_value=metering), \
                mock.patch.object(VE, "set_scene_value") as written:
            settled = VE.settle_exposure_state(None)
        self.assertTrue(settled.settled)
        self.assertEqual({call.args[1]: call.args[2] for call in written.call_args_list},
                         {VE.SCENE_ADAPTED_LUMINANCE_PROP: 0.5, VE.SCENE_MEAN_LOG_LUMINANCE_PROP: -8.0})


def _planet_scene(light=9.0):
    """The compositor tree of a planet package (``crates/starbreaker-nodes/src/display.rs``), switched off."""
    socket = lambda value: SimpleNamespace(default_value=value)
    display = SimpleNamespace(label="Game Display", inputs={"Image": socket(None), "Light On Ground": socket(light)})
    switch = SimpleNamespace(label="Game Display or AgX",
                             inputs={"Switch": socket(False), "Off": socket(None), "On": socket(None)})
    layers = SimpleNamespace(label="", inputs={})
    scene = _scene()
    scene.render.use_compositing = False
    scene.compositing_node_group = SimpleNamespace(nodes=[layers, display, switch])
    scene.view_settings = SimpleNamespace(view_transform="AgX", look="AgX - Punchy", exposure=5.0)
    return scene, switch


class GameDisplayTests(unittest.TestCase):
    """A planet package has the display of the game in its compositor (WOR-5002, WOR-5018)."""

    metering = SimpleNamespace(exposure=0.25)

    def setUp(self):
        self.view = _space("SOLID")
        self.view.shading.use_compositor = "DISABLED"
        self.scene, self.switch = _planet_scene()
        area = SimpleNamespace(type="VIEW_3D", spaces=[self.view])
        window = SimpleNamespace(scene=self.scene, screen=SimpleNamespace(areas=[area]))
        bpy = sys.modules["bpy"]
        self._saved = getattr(bpy, "context", None)
        bpy.context = SimpleNamespace(window_manager=SimpleNamespace(windows=[window]))

    def tearDown(self):
        sys.modules["bpy"].context = self._saved

    def test_the_meter_gets_the_light_on_the_ground_of_the_scene(self):
        with mock.patch.object(VE, "camera_fov_deg", return_value=60.0), \
                mock.patch.object(VE, "_render_linear", return_value="picture"), \
                mock.patch.object(VE, "auto_exposure") as meter:
            VE.meter_scene(self.scene, "params")
            self.scene.compositing_node_group = None  # a ship
            VE.meter_scene(self.scene, "params")
        self.assertEqual([call.args for call in meter.call_args_list],
                         [("picture", 60.0, "params", 9.0), ("picture", 60.0, "params", None)])

    def test_the_display_exposes_the_picture_and_the_view_does_not_do_it_again(self):
        self.assertTrue(VE.apply_view_exposure(self.scene, self.metering))
        view = self.scene.view_settings
        self.assertEqual((view.view_transform, view.look, view.exposure), ("Standard", "None", 0.0))
        self.assertTrue(self.scene.render.use_compositing and self.switch.inputs["Switch"].default_value)
        self.assertEqual(self.view.shading.use_compositor, "ALWAYS")

    def test_a_scene_without_the_display_gets_the_exposure_on_the_view(self):
        self.scene.compositing_node_group = SimpleNamespace(nodes=[SimpleNamespace(label="Mine", inputs={})])
        self.assertFalse(VE.apply_view_exposure(self.scene, self.metering))
        self.assertEqual(self.scene.view_settings.exposure, -2.0)
        self.assertFalse(self.scene.render.use_compositing)
        self.assertEqual(self.view.shading.use_compositor, "DISABLED")


if __name__ == "__main__":
    unittest.main()
