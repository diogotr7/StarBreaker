"""The instance glow of a GeomLink-linked brush (`runtime/instance_glow.py`, WOR-1382).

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
    linked_instance_glows,
    sync_instance_glow,
)


def light(brush="7", container=0, multiplier=2.0, active="on", **states):
    return {"geom_link_brush_key": brush, "source_container_index": container, "glow_multiplier": multiplier,
            "active_state": active, "states": states}


ON = {"color": [1.0, 0.5, 0.25], "intensity_raw": 3.0}
OFF = {"color": [1.0, 0.5, 0.25], "intensity_raw": 0.0}


class LinkedInstanceGlowTests(unittest.TestCase):
    def test_a_light_gives_colour_times_intensity_times_multiplier(self) -> None:
        glows = linked_instance_glows({"interiors": [{"lights": [light(on=ON, off=OFF)]}]})
        self.assertEqual(json.loads(glows[(0, "7")]),
                         {"active": [6.0, 3.0, 1.5], "states": {"off": [0.0, 0.0, 0.0], "on": [6.0, 3.0, 1.5]}})

    def test_the_lights_of_a_brush_add_up_over_every_light_list(self) -> None:
        scene = {"interiors": [{"lights": [light(on=ON)]}], "children": [{"lights": [light(multiplier=1.0, on=ON)]}],
                 "root_entity": {"lights": [light(active="off", on=ON, off=OFF)]}}
        payload = json.loads(linked_instance_glows(scene)[(0, "7")])
        self.assertEqual(payload["active"], [9.0, 4.5, 2.25])  # the root light is off
        self.assertEqual(payload["states"]["on"], [15.0, 7.5, 3.75])

    def test_the_brush_is_named_by_its_container_and_key(self) -> None:
        scene = {"interiors": [{"lights": [light(on=ON), light(container=1, on=ON), light(brush="8", on=ON)]}]}
        self.assertEqual(sorted(linked_instance_glows(scene)), [(0, "7"), (0, "8"), (1, "7")])

    def test_a_light_without_a_link_or_a_multiplier_adds_nothing(self) -> None:
        unlinked = {k: v for k, v in light(on=ON).items() if k != "geom_link_brush_key"}
        no_multiplier = {k: v for k, v in light(on=ON).items() if k != "glow_multiplier"}
        self.assertEqual(linked_instance_glows({"interiors": [{"lights": [unlinked, no_multiplier]}]}), {})

    def test_a_state_without_colour_or_intensity_is_left_out(self) -> None:
        glows = linked_instance_glows({"interiors": [{"lights": [light(on=ON, dim={"intensity_raw": 1.0}, dark={"color": [1, 1, 1]})]}]})
        self.assertEqual(list(json.loads(glows[(0, "7")])["states"]), ["on"])

    def test_a_temperature_state_has_the_colour_of_its_temperature(self) -> None:
        warm = {"color": [0.0, 0.0, 1.0], "intensity_raw": 1.0, "use_temperature": True, "temperature": 3000.0}
        payload = json.loads(linked_instance_glows({"interiors": [{"lights": [light(multiplier=1.0, on=warm)]}]})[(0, "7")])
        for got, want in zip(payload["active"], kelvin_to_linear_rgb(3000.0)):
            self.assertAlmostEqual(got, want)

    def test_kelvin_is_clamped_to_the_range_of_the_exporter(self) -> None:
        self.assertEqual(kelvin_to_linear_rgb(100.0), kelvin_to_linear_rgb(1000.0))
        self.assertEqual(kelvin_to_linear_rgb(90000.0), kelvin_to_linear_rgb(40000.0))


class SyncTests(unittest.TestCase):
    TEXT = json.dumps({"active": [1.0, 2.0, 3.0], "states": {"off": [0.0, 0.0, 0.0]}})

    def test_the_value_of_a_state_or_of_the_active_states(self) -> None:
        self.assertEqual(instance_glow_rgb(self.TEXT), (1.0, 2.0, 3.0))
        self.assertEqual(instance_glow_rgb(self.TEXT, "off"), (0.0, 0.0, 0.0))
        self.assertIsNone(instance_glow_rgb(self.TEXT, "emergency"))
        self.assertIsNone(instance_glow_rgb("not json"))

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

    def test_a_refresh_keeps_a_state_chosen_before_the_save(self) -> None:
        obj = {"starbreaker_instance_glow": self.TEXT, "starbreaker_instance_glow_rgb": [0.0, 0.0, 0.0]}
        self.assertFalse(sync_instance_glow(obj, keep_existing=True))
        self.assertEqual(obj["starbreaker_instance_glow_rgb"], [0.0, 0.0, 0.0])


if __name__ == "__main__":  # pragma: no cover
    unittest.main()
