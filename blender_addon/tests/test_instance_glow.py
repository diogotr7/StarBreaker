"""The instance glow of a GeomLink-linked brush (`runtime/instance_glow.py`, WOR-1382;
light-side geometry term and ``link_ignores_color``, WOR-1524).

The values are synthetic: arbitrary colours, intensities and multipliers that
show each term of the rule, not game values."""

from __future__ import annotations

import json
import math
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
            "light_type": "Omni", "bulb_radius_m": 1.0, "active_state": active, "states": states}


G = 16.0 * math.pi  # geometry term of light(): an omni of bulb radius 1 m, 4π (1 + 1)²


def scaled(values, factor=G):
    return [v * factor for v in values]


ON = {"color": [1.0, 0.5, 0.25], "intensity_raw": 3.0}
OFF = {"color": [1.0, 0.5, 0.25], "intensity_raw": 0.0}


class LinkedInstanceGlowTests(unittest.TestCase):
    def test_a_light_gives_colour_times_intensity_times_multiplier(self) -> None:
        glows = linked_instance_glows({"interiors": [{"lights": [light(on=ON, off=OFF)]}]})
        self.assertEqual(json.loads(glows[(0, "7")]),
                         {"active": scaled([6.0, 3.0, 1.5]), "states": {"off": [0.0, 0.0, 0.0], "on": scaled([6.0, 3.0, 1.5])}})

    def test_the_lights_of_a_brush_add_up_over_every_light_list(self) -> None:
        scene = {"interiors": [{"lights": [light(on=ON)]}], "children": [{"lights": [light(multiplier=1.0, on=ON)]}],
                 "root_entity": {"lights": [light(active="off", on=ON, off=OFF)]}}
        payload = json.loads(linked_instance_glows(scene)[(0, "7")])
        for got, want in zip(payload["active"], scaled([9.0, 4.5, 2.25])):  # the root light is off
            self.assertAlmostEqual(got, want)
        for got, want in zip(payload["states"]["on"], scaled([15.0, 7.5, 3.75])):
            self.assertAlmostEqual(got, want)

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
        for got, want in zip(payload["active"], scaled(kelvin_to_linear_rgb(3000.0))):
            self.assertAlmostEqual(got, want)

    def _active(self, **fields):
        glows = linked_instance_glows({"interiors": [{"lights": [{**light(multiplier=1.0, on=ON), **fields}]}]})
        return json.loads(glows[(0, "7")])["active"] if glows else None

    def assertRgb(self, got, want) -> None:
        for g, w in zip(got, want):
            self.assertAlmostEqual(g, w, places=9)

    def test_an_omni_term_is_4pi_one_plus_bulb_radius_squared(self) -> None:
        self.assertRgb(self._active(bulb_radius_m=0.5), scaled([3.0, 1.5, 0.75], 4 * math.pi * 2.25))
        # the setter clamps the bulb radius to 2 mm
        self.assertRgb(self._active(light_type="SoftOmni", bulb_radius_m=0.0), scaled([3.0, 1.5, 0.75], 4 * math.pi * 1.002 ** 2))

    def test_a_projector_term_is_the_frustum_solid_angle_halved_with_a_texture(self) -> None:
        omega = 4 * math.asin(math.sin(math.radians(45.0)) ** 2)
        self.assertRgb(self._active(light_type="Projector", bulb_radius_m=0.5, outer_angle=45.0), scaled([3.0, 1.5, 0.75], omega * 2.25))
        self.assertRgb(self._active(light_type="Projector", bulb_radius_m=0.5, outer_angle=45.0, projector_texture="t.dds"),
                       scaled([3.0, 1.5, 0.75], 0.5 * omega * 2.25))
        wide = 4 * math.asin(math.sin(math.radians(87.5)) ** 2)  # half FOV clamped to 87.5 degrees
        self.assertRgb(self._active(light_type="Projector", bulb_radius_m=0.5, outer_angle=89.0), scaled([3.0, 1.5, 0.75], wide * 2.25))

    def test_a_planar_term_is_its_area_times_one_plus_inverse_radius_squared(self) -> None:
        self.assertRgb(self._active(light_type="Planar", plane_width_m=1.0, plane_height_m=3.0), scaled([3.0, 1.5, 0.75], 12.0))
        r = 1.004 / 4  # each side clamped to 4 mm
        self.assertRgb(self._active(light_type="Planar", plane_width_m=1.0, plane_height_m=0.0),
                       scaled([3.0, 1.5, 0.75], 0.004 * (1 + 1 / r) ** 2))

    def test_link_ignores_color_glows_with_the_luminance_in_every_channel(self) -> None:
        luminance = 0.2126 * 3.0 + 0.7152 * 1.5 + 0.0722 * 0.75
        self.assertRgb(self._active(link_ignores_color=True), [luminance * G] * 3)

    def test_a_light_without_its_geometry_adds_nothing(self) -> None:
        self.assertIsNone(self._active(light_type="Projector", outer_angle=None))
        self.assertIsNone(self._active(light_type="Planar", plane_width_m=None, plane_height_m=1.0))
        self.assertIsNone(self._active(light_type="Ambient"))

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
