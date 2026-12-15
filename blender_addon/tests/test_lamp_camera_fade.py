"""The engine's camera-distance fade of a lamp (WOR-1966), bpy-free part. Values are synthetic.

``K = smoothstep(min, min + minFade, d) * (1 - smoothstep(max - maxFade, max, d))``, ``d`` the
lamp-to-camera distance; a side whose field is missing or whose fade width is not > 0 is off.
"""
import importlib.util
from pathlib import Path
import sys
from types import ModuleType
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


if __name__ == "__main__":
    unittest.main()
