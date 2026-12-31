"""The cloud time control of a planet scene (WOR-4977), with a stub of bpy."""

from __future__ import annotations

import importlib.util
import json
from pathlib import Path
import sys
import tempfile
from types import ModuleType, SimpleNamespace
import unittest
from unittest import mock

MODULE = Path(__file__).resolve().parents[1] / "starbreaker_addon/planet_clouds.py"
#: 8.33 m/s on microTech.
WIND = {"speed": 180.0, "turns_per_second": -2.0e-7, "noise_ratio": 0.25}


def _load():
    bpy, props, types = ModuleType("bpy"), ModuleType("bpy.props"), ModuleType("bpy.types")
    for name in ("BoolProperty", "FloatProperty", "StringProperty"):
        setattr(props, name, lambda **_options: None)
    types.Operator = object
    bpy.props, bpy.types, bpy.data = props, types, SimpleNamespace(filepath="")
    spec = importlib.util.spec_from_file_location("sb_planet_clouds", MODULE)
    module = importlib.util.module_from_spec(spec)
    with mock.patch.dict(sys.modules, {"bpy": bpy, "bpy.props": props, "bpy.types": types}):
        spec.loader.exec_module(module)
    return module


class _Object(dict):
    is_editable = True

    def __init__(self, name, **properties):
        super().__init__(properties)
        self.name, self.tags, self.keys_at = name, 0, []

    def update_tag(self):
        self.tags += 1

    def keyframe_insert(self, path):
        self.keys_at.append((path, self["cloud_time"]))


class _Layout:
    """Records the rows of a panel."""

    def __init__(self, rows=None):
        self.rows = [] if rows is None else rows

    def box(self):
        return _Layout(self.rows)

    def row(self, **_options):
        return _Layout(self.rows)

    def label(self, text, **_options):
        self.rows.append(text)

    def prop(self, obj, path, **_options):
        self.rows.append((obj.name, path))

    def prop_decorator(self, obj, path):
        self.rows.append(("key", obj.name, path))

    def operator(self, _name, **_options):
        button = SimpleNamespace()
        self.rows.append(button)
        return button


def _context(*objects, auto_key=False):
    scene_objects = mock.MagicMock()
    scene_objects.__iter__.side_effect = lambda: iter(objects)
    scene_objects.get.side_effect = {obj.name: obj for obj in objects}.get
    return SimpleNamespace(scene=SimpleNamespace(
        objects=scene_objects, tool_settings=SimpleNamespace(use_keyframe_insert_auto=auto_key)))


class PlanetCloudsTests(unittest.TestCase):
    def setUp(self):
        self.module = _load()
        folder = tempfile.TemporaryDirectory()
        self.addCleanup(folder.cleanup)
        self.folder = Path(folder.name)

    def _package(self, clouds, body="stanton4"):
        planet = {"id": body} if clouds is None else {"id": body, "clouds": clouds}
        (self.folder / "scene.json").write_text(json.dumps({"planet": planet}), encoding="utf-8")
        self.module.bpy.data.filepath = str(self.folder / "scene.blend")

    def _draw(self, *objects):
        layout = _Layout()
        return self.module.draw(layout, _context(*objects)), layout.rows

    def _press(self, clouds, seconds=0.0, reset=False, auto_key=False, name=None):
        operator = self.module.STARBREAKER_OT_move_clouds()
        operator.object_name, operator.seconds, operator.reset = name or clouds.name, seconds, reset
        operator.report = mock.Mock()
        return operator.execute(_context(clouds, auto_key=auto_key))

    def test_the_panel_shows_the_property_of_the_object_and_the_speed_of_the_package(self):
        self._package({"changes_in_game": True, "wind": WIND})
        drawn, rows = self._draw(_Object("stanton4"), _Object("stanton4 Clouds", cloud_time=90000.0))
        self.assertTrue(drawn)
        self.assertIn(("stanton4 Clouds", '["cloud_time"]'), rows)
        self.assertIn(("key", "stanton4 Clouds", '["cloud_time"]'), rows)
        self.assertIn("Time: 1 d 01:00:00", rows)
        self.assertIn("Moved: 6.48° around the planet", rows)  # 90000 x 2e-7 x 360
        self.assertIn("Full turn: 57.9 days", rows)

    def test_the_time_works_in_a_file_with_no_package(self):
        drawn, rows = self._draw(_Object("stanton4 Clouds", cloud_time=0.0))
        self.assertTrue(drawn)
        self.assertIn(("stanton4 Clouds", '["cloud_time"]'), rows)
        self.assertFalse([row for row in rows if str(row).startswith("Moved")])

    def test_the_speed_is_not_that_of_another_body(self):
        self._package({"changes_in_game": True, "wind": WIND})
        _, rows = self._draw(_Object("pyro1 Clouds", cloud_time=5.0))
        self.assertFalse([row for row in rows if str(row).startswith("Moved")])

    def test_clouds_that_do_not_change_say_so(self):
        for clouds in ({"changes_in_game": False, "wind": None}, {"changes_in_game": False}):
            with self.subTest(clouds=clouds):
                self._package(clouds, "pyro2")
                self.module._read_planet.cache_clear()
                drawn, rows = self._draw(_Object("pyro2 Clouds"))
                self.assertTrue(drawn)
                self.assertEqual(rows, ["pyro2: the clouds do not change in the game"])

    def test_a_package_from_before_the_cloud_time_asks_for_a_new_export(self):
        self._package({"changes_in_game": True})
        self.assertEqual(self._draw(_Object("stanton4 Clouds"))[1], ["stanton4: export it again to move its clouds"])

    def test_no_clouds_no_rows(self):
        self._package(None)
        self.assertEqual(self._draw(_Object("stanton4"), _Object("My Clouds")), (False, []))

    def test_a_ship_does_not_read_its_package(self):
        self._package(None)
        with mock.patch.object(self.module, "load_planet") as load:
            self.assertFalse(self._draw(_Object("Hull"))[0])
        load.assert_not_called()

    def test_the_buttons_move_the_time_and_reset_it(self):
        clouds = _Object("stanton4 Clouds", cloud_time=100.0)
        self.assertEqual(self._press(clouds, 3600.0), {"FINISHED"})
        self.assertEqual((clouds["cloud_time"], clouds.tags, clouds.keys_at), (3700.0, 1, []))
        self._press(clouds, reset=True)
        self.assertEqual(clouds["cloud_time"], 0.0)
        self.assertIsInstance(clouds["cloud_time"], float)  # an int would change the type of the property

    def test_a_button_sets_a_key_with_auto_keying(self):
        clouds = _Object("stanton4 Clouds", cloud_time=0.0)
        self._press(clouds, 60.0, auto_key=True)
        self.assertEqual(clouds.keys_at, [('["cloud_time"]', 60.0)])

    def test_a_button_adds_no_property_to_an_object_without_one(self):
        clouds = _Object("pyro2 Clouds")
        self.assertEqual(self._press(clouds, 60.0), {"CANCELLED"})
        self.assertNotIn("cloud_time", clouds)

    def test_the_time_before_the_start(self):
        self.assertEqual(self.module.duration_text(-3661), "-01:01:01")


if __name__ == "__main__":
    unittest.main()
