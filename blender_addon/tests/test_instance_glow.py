"""The instance glow of a GeomLink-linked brush (`runtime/instance_glow.py`, WOR-1382;
light-side geometry term and ``link_ignores_color``, WOR-1524).

The values are synthetic: arbitrary colours, intensities and multipliers that
show each term of the rule, not game values."""

from __future__ import annotations

import json
import sys
import types
import unittest
from pathlib import Path

ADDON_ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ADDON_ROOT))

if "mathutils" not in sys.modules:  # runtime/constants.py builds two matrices at import
    class _Stub:
        def __init__(self, *args, **kwargs) -> None:
            pass

        def inverted(self) -> "_Stub":
            return self

    mathutils = types.ModuleType("mathutils")
    mathutils.Matrix = mathutils.Quaternion = _Stub
    sys.modules["mathutils"] = mathutils
if "starbreaker_addon" not in sys.modules:
    package = types.ModuleType("starbreaker_addon")
    package.__path__ = [str(ADDON_ROOT / "starbreaker_addon")]
    sys.modules["starbreaker_addon"] = package
if "starbreaker_addon.runtime" not in sys.modules:
    runtime_package = types.ModuleType("starbreaker_addon.runtime")
    runtime_package.__path__ = [str(ADDON_ROOT / "starbreaker_addon" / "runtime")]
    sys.modules["starbreaker_addon.runtime"] = runtime_package

from starbreaker_addon.runtime.instance_glow import (  # noqa: E402
    instance_glow_rgb,
    kelvin_to_linear_rgb,
    sync_instance_glow,
)






class SyncTests(unittest.TestCase):
    TEXT = json.dumps({"active": [1.0, 2.0, 3.0], "states": {"off": [0.0, 0.0, 0.0]}})

    def test_the_value_of_a_state_or_of_the_active_states(self) -> None:
        self.assertEqual(instance_glow_rgb(self.TEXT), (1.0, 2.0, 3.0))
        self.assertEqual(instance_glow_rgb(self.TEXT, "off"), (0.0, 0.0, 0.0))
        self.assertIsNone(instance_glow_rgb(self.TEXT, "emergency"))
        self.assertIsNone(instance_glow_rgb("not json"))

    def test_kelvin_is_clamped_to_the_range_of_the_exporter(self) -> None:
        self.assertEqual(kelvin_to_linear_rgb(100.0), kelvin_to_linear_rgb(1000.0))
        self.assertEqual(kelvin_to_linear_rgb(90000.0), kelvin_to_linear_rgb(40000.0))

    def test_the_object_gets_the_rgb_property(self) -> None:
        obj = {"starbreaker_instance_glow": self.TEXT}
        self.assertTrue(sync_instance_glow(obj))
        self.assertEqual(obj["starbreaker_instance_glow_rgb"], [1.0, 2.0, 3.0])
        self.assertTrue(sync_instance_glow(obj, "off"))
        self.assertEqual(obj["starbreaker_instance_glow_rgb"], [0.0, 0.0, 0.0])

    def test_a_state_the_object_lacks_keeps_its_value(self) -> None:
        obj = {"starbreaker_instance_glow": self.TEXT, "starbreaker_instance_glow_rgb": [5.0, 5.0, 5.0]}
        self.assertFalse(sync_instance_glow(obj, "emergency"))
        self.assertEqual(obj["starbreaker_instance_glow_rgb"], [5.0, 5.0, 5.0])

    def test_a_second_run_keeps_a_state_chosen_before_the_save(self) -> None:
        obj = {"starbreaker_instance_glow": self.TEXT, "starbreaker_instance_glow_rgb": [0.0, 0.0, 0.0]}
        self.assertFalse(sync_instance_glow(obj, keep_existing=True))
        self.assertEqual(obj["starbreaker_instance_glow_rgb"], [0.0, 0.0, 0.0])


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
