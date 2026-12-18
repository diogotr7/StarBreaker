"""A light's ``affects_fog`` flag in Cycles (WOR-2468).

The engine lights fog from its tiled light grid and skips a light whose
``affectsFog`` is false (scene.json ``affects_fog``). The importer keeps such a
lamp, and its glossy copy, out of volume-scatter rays; null keeps the default.
"""
import importlib.util
from pathlib import Path
import unittest

PATH = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime/lamp_fog.py"
SPEC = importlib.util.spec_from_file_location("lamp_fog_under_test", PATH)
MODULE = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(MODULE)


class _Lamp:
    def __init__(self):
        self.visible_volume_scatter = True


class LampFogTests(unittest.TestCase):
    def test_false_hides_every_lamp_from_volume_scatter(self):
        lamps = [_Lamp(), _Lamp()]
        MODULE.apply_affects_fog(lamps, False)
        self.assertEqual([lamp.visible_volume_scatter for lamp in lamps], [False, False])

    def test_true_or_null_keeps_the_default(self):
        for flag in (True, None):
            lamp = _Lamp()
            MODULE.apply_affects_fog([lamp], flag)
            self.assertTrue(lamp.visible_volume_scatter)


if __name__ == "__main__":
    unittest.main()
