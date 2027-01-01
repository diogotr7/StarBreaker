"""The owner's render rule (WOR-1317, WOR-1986): denoise on, a GPU denoiser, 64 samples, 256 at most.

``starbreaker_addon/runtime/render_rule.py`` holds the rule; ``render_shots.py`` takes its
default and its cap, and has no way to turn denoise off.
"""

from __future__ import annotations

import sys
import types
import unittest
from pathlib import Path
from unittest import mock

ADDON = Path(__file__).resolve().parents[1]
SCRIPTS = ADDON / "scripts" / "shader_compare"
sys.path.insert(0, str(ADDON / "starbreaker_addon" / "runtime"))  # bpy-free module

import render_rule  # noqa: E402


def _import_render_shots():
    """Import the script with stand-ins for the Blender-only modules it imports."""
    names = ("bpy", "numpy", "camera_spec", "game_tonemap", "starbreaker_addon",
             "starbreaker_addon.runtime", "starbreaker_addon.runtime.auto_exposure",
             "starbreaker_addon.runtime.view_exposure", "starbreaker_addon.runtime.constants",
             "starbreaker_addon.runtime.render_rule")
    fakes = {name: types.ModuleType(name) for name in names}
    fakes["camera_spec"].ShotCamera = fakes["camera_spec"].load_camera = object
    fakes["game_tonemap"].display_map = object
    fakes["starbreaker_addon.runtime.auto_exposure"].MIDDLE_GREY = 0.18
    fakes["starbreaker_addon.runtime.auto_exposure"].COMPARE_4_10_PARAMS = object
    fakes["starbreaker_addon.runtime.auto_exposure"].auto_exposure = object
    fakes["starbreaker_addon.runtime.view_exposure"].set_exposure_state = object
    fakes["starbreaker_addon.runtime.view_exposure"].settle_exposure_state = object
    consts = fakes["starbreaker_addon.runtime.constants"]
    consts.LIGHTING_MODE_GAME_MATCH = consts.PROP_AREA_LIGHT_REPORT = consts.PROP_PACKAGE_ROOT = ""
    consts.LIGHTING_MODE_REALISTIC = consts.SCENE_LIGHTING_MODE_PROP = ""
    fakes["starbreaker_addon.runtime.render_rule"] = render_rule
    with mock.patch.dict(sys.modules, fakes), mock.patch.object(sys, "path", [str(SCRIPTS), *sys.path]):
        sys.modules.pop("render_shots", None)
        import render_shots
    return render_shots


render_shots = _import_render_shots()


def cycles_settings():
    # The viewport (preview_*) values are Blender 5.3.1's defaults, weaker than the F12 ones.
    return types.SimpleNamespace(
        samples=4096, use_denoising=False, denoiser="OPTIX", denoising_use_gpu=False,
        denoising_prefilter="ACCURATE", denoising_quality="HIGH", denoising_input_passes="RGB_ALBEDO_NORMAL",
        use_preview_denoising=False, preview_denoiser="AUTO", preview_denoising_prefilter="FAST",
        preview_denoising_quality="BALANCED", preview_denoising_input_passes="RGB_ALBEDO",
        preview_denoising_use_gpu=False)


def viewport_denoise(cy):
    return (cy.use_preview_denoising, cy.preview_denoiser, cy.preview_denoising_prefilter,
            cy.preview_denoising_quality, cy.preview_denoising_input_passes, cy.preview_denoising_use_gpu)


class FakePrefs:
    """The Cycles add-on preferences: ``devices`` lists the devices of the chosen kind and the CPU."""

    def __init__(self, kinds) -> None:
        self.kinds, self.compute_device_type, self.devices = kinds, "NONE", []

    def get_devices(self) -> None:
        self.devices = [types.SimpleNamespace(type=k, use=False) for k in self.kinds
                        if k in (self.compute_device_type, "CPU")]


class RenderRuleTests(unittest.TestCase):
    def test_apply_turns_on_a_gpu_denoiser(self) -> None:
        cy = cycles_settings()
        used = render_rule.apply_render_rule(cy, 64, FakePrefs(["CUDA", "OPTIX", "CPU"]))
        self.assertEqual((cy.samples, cy.use_denoising, cy.denoiser, cy.denoising_use_gpu),
                         (64, True, "OPENIMAGEDENOISE", True))
        self.assertEqual(used, {"samples": 64, "denoise": True, "denoiser": "OPENIMAGEDENOISE",
                                "denoiser_gpu": True})

    def test_apply_leaves_the_viewport_alone(self) -> None:
        # The exposure meter applies the rule for one render and puts back only the F12 settings.
        cy = cycles_settings()
        before = viewport_denoise(cy)
        render_rule.apply_render_rule(cy, 64)
        self.assertEqual(viewport_denoise(cy), before)

    def test_match_viewport_keeps_the_scene_denoiser(self) -> None:
        # WOR-2640: the viewport kept Blender's prefilter FAST, quality BALANCED and albedo-only passes.
        # The exporter picks the denoiser of a package scene.blend; opening it copies the other F12
        # denoise settings to the viewport.
        cy = cycles_settings()
        cy.use_denoising = True
        render_rule.match_viewport_denoise(cy)
        self.assertEqual(viewport_denoise(cy), (True, "AUTO", "ACCURATE", "HIGH", "RGB_ALBEDO_NORMAL", False))
        self.assertEqual((cy.samples, cy.denoiser), (4096, "OPTIX"))  # F12 is not touched

    def test_match_viewport_from_factory_scene_stays_off_cpu_oidn(self) -> None:
        # Blender 5.3.1 --factory-startup: F12 is OpenImageDenoise on the CPU, the viewport AUTO on
        # the GPU. Copying the denoiser or GPU switch would put the viewport on CPU OIDN, which
        # is slower.
        cy = cycles_settings()
        cy.denoiser, cy.denoising_use_gpu, cy.preview_denoising_use_gpu = "OPENIMAGEDENOISE", False, True
        render_rule.match_viewport_denoise(cy)
        self.assertEqual((cy.preview_denoiser, cy.preview_denoising_use_gpu), ("AUTO", True))

    def test_the_gpu_devices_are_turned_on(self) -> None:
        # Cycles denoises on the CPU, with no message, when no GPU device is on in the preferences.
        prefs = FakePrefs(["CUDA", "OPTIX", "CPU"])
        render_rule.apply_render_rule(cycles_settings(), 64, prefs)
        self.assertEqual(prefs.compute_device_type, "OPTIX")
        self.assertEqual([(d.type, d.use) for d in prefs.devices], [("OPTIX", True), ("CPU", False)])

    def test_no_gpu_is_reported(self) -> None:
        used = render_rule.apply_render_rule(cycles_settings(), 64, FakePrefs(["CPU"]))
        self.assertIs(used["denoiser_gpu"], False)
        self.assertIsNone(render_rule.apply_render_rule(cycles_settings(), 64)["denoiser_gpu"])

    def test_more_than_256_samples_stops(self) -> None:
        cy = cycles_settings()
        with self.assertRaises(ValueError):
            render_rule.apply_render_rule(cy, 257)
        self.assertEqual(cy.samples, 4096)  # nothing set
        render_rule.check_samples(256)

    def test_no_samples_stops(self) -> None:
        with self.assertRaises(ValueError):
            render_rule.check_samples(0)


class RenderShotsArgsTests(unittest.TestCase):
    def parse(self, *args):
        with mock.patch.object(sys, "argv", ["blender", "--", "out", "--camera", "a.json", *args]):
            return render_shots.parse_args()

    def test_default_is_64_samples(self) -> None:
        self.assertEqual(self.parse()["samples"], 64)

    def test_more_than_256_samples_stops_the_script(self) -> None:
        with self.assertRaises(SystemExit) as stop:
            self.parse("--samples", "4096")
        self.assertIn("256", str(stop.exception.code))

    def test_no_denoise_flag_is_gone(self) -> None:
        with self.assertRaises(SystemExit):
            self.parse("--no-denoise")


if __name__ == "__main__":
    unittest.main()
