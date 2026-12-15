"""The engine's camera-distance fade of a lamp (WOR-1966), bpy-free part. Values are synthetic.

``K = smoothstep(min, min + minFade, d) * (1 - smoothstep(max - maxFade, max, d))``, ``d`` the
lamp-to-camera distance; a side whose field is missing or whose fade width is not > 0 is off.
"""
import importlib.util
from pathlib import Path
import sys
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch

RUNTIME = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime"


def _load():
    package = ModuleType("sb_camera_fade_runtime")
    package.__path__ = [str(RUNTIME)]
    with patch.dict(sys.modules, {package.__name__: package}):
        spec = importlib.util.spec_from_file_location(package.__name__ + ".lamp_camera_fade",
                                                      RUNTIME / "lamp_camera_fade.py")
        module = importlib.util.module_from_spec(spec)
        module.__package__ = package.__name__
        spec.loader.exec_module(module)
        return module


FADE = _load()


def _record(min_d=None, min_f=None, max_d=None, max_f=None):
    return {"fade_min_distance_m": min_d, "fade_min_fade_m": min_f,
            "fade_max_distance_m": max_d, "fade_max_fade_m": max_f}


class CameraFadeTests(unittest.TestCase):
    def test_window_from_record(self):
        self.assertEqual(FADE.fade_window(_record(0.5, 2.0, 9.0, 3.0)), ((0.5, 2.5), (6.0, 9.0)))

    def test_side_off_when_missing_or_zero_width(self):
        self.assertEqual(FADE.fade_window(_record(0.0, 0.0, 4.0, 1.5)), (None, (2.5, 4.0)))
        self.assertEqual(FADE.fade_window(_record(0.5, 2.0, None, None)), ((0.5, 2.5), None))
        self.assertIsNone(FADE.fade_window(_record()))
        self.assertIsNone(FADE.fade_window({}))

    def test_factor_is_smoothstep_on_each_side(self):
        window = FADE.fade_window(_record(1.0, 2.0, 10.0, 4.0))
        self.assertEqual(FADE.camera_fade(window, 0.5), 0.0)
        self.assertAlmostEqual(FADE.camera_fade(window, 2.0), 0.5)  # middle of the near side
        self.assertEqual(FADE.camera_fade(window, 4.0), 1.0)
        self.assertAlmostEqual(FADE.camera_fade(window, 7.0), 0.84375)  # t = 0.25 into the far side
        self.assertEqual(FADE.camera_fade(window, 11.0), 0.0)

    def test_off_side_is_one(self):
        self.assertEqual(FADE.camera_fade((None, (2.0, 3.0)), 0.0), 1.0)
        self.assertEqual(FADE.camera_fade(((2.0, 3.0), None), 50.0), 1.0)


class _Variables(list):
    def new(self):
        variable = SimpleNamespace(name="", type="", targets=[SimpleNamespace()])
        self.append(variable)
        return variable


class DistanceDriverTests(unittest.TestCase):
    """WOR-2040: a scene with no camera when the driver is first evaluated (a scene built headless,
    or opened with none) made the camera variables fail; Blender then marks the driver invalid and
    never evaluates it again, so every lamp kept its distance to the world origin."""

    def test_camera_variables_fall_back_instead_of_failing(self):
        driver = SimpleNamespace(variables=_Variables())
        socket = SimpleNamespace(driver_add=lambda path: SimpleNamespace(driver=driver))
        FADE._drive_distance(None, SimpleNamespace(outputs=[socket]), object())
        camera = [v for v in driver.variables if v.type == "CONTEXT_PROP"]
        self.assertEqual([v.name for v in camera], ["cx", "cy", "cz"])
        for variable in camera:
            self.assertTrue(getattr(variable.targets[0], "use_fallback_value", False), variable.name)
            self.assertEqual(variable.targets[0].fallback_value, 0.0)


if __name__ == "__main__":
    unittest.main()
