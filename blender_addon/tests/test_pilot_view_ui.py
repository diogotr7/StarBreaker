"""Pilot-view-only UI screens (WOR-2196): hidden from the render in Game match, shown in Realistic.

Game fact (WOR-2191): a UI owner tagged ``Vehicle`` shows only in the seated pilot view; the
Game match compares are free-cam frames. The tags come from ``ui_bindings[].owner_visibility_tags``.
"""

import importlib.util
from pathlib import Path
import sys
from types import ModuleType
import unittest

RUNTIME = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime"
PROP = "starbreaker_ui_pilot_view_only"
HIDDEN = "starbreaker_pilot_view_hidden"


def _load_lighting_mode():
    package = ModuleType("sb_pilot_view_runtime")
    package.__path__ = [str(RUNTIME)]
    constants = ModuleType(package.__name__ + ".constants")
    constants.LIGHTING_MODE_GAME_MATCH = "GAME_MATCH"
    constants.SCENE_LIGHTING_MODE_DEFAULT = "REALISTIC"
    constants.SCENE_LIGHTING_MODE_PROP = "starbreaker_lighting_mode"
    constants.SCENE_GAME_MATCH_FLAG_PROP = "starbreaker_game_match"
    constants.PROP_UI_PILOT_VIEW_ONLY = PROP
    constants.PROP_UI_PILOT_VIEW_HIDDEN = HIDDEN
    # The real tag set, read from constants.py so the test tracks it.
    source = (RUNTIME / "constants.py").read_text()
    line = next(row for row in source.splitlines() if row.startswith("PILOT_VIEW_OWNER_TAGS"))
    constants.PILOT_VIEW_OWNER_TAGS = eval(line.split("=", 1)[1])
    sys.modules[package.__name__] = package
    sys.modules[constants.__name__] = constants
    spec = importlib.util.spec_from_file_location(package.__name__ + ".lighting_mode", RUNTIME / "lighting_mode.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class _Obj(dict):
    hide_render = False


class PilotViewUiTests(unittest.TestCase):
    def setUp(self):
        self.lm = _load_lighting_mode()

    def test_vehicle_tag_marks_pilot_view_only(self):
        self.assertTrue(self.lm.is_pilot_view_only({"owner_visibility_tags": ["Vehicle"]}))

    def test_untagged_and_older_exports_are_not_pilot_view_only(self):
        self.assertFalse(self.lm.is_pilot_view_only({"owner_visibility_tags": []}))
        self.assertFalse(self.lm.is_pilot_view_only({}))

    def test_game_match_hides_marked_objects_and_realistic_shows_them(self):
        hud, mfd = _Obj({PROP: True}), _Obj()
        self.assertEqual(self.lm.sync_pilot_view_ui([hud, mfd], True), 1)
        self.assertTrue(hud.hide_render)
        self.assertFalse(mfd.hide_render)
        self.lm.sync_pilot_view_ui([hud, mfd], False)
        self.assertFalse(hud.hide_render)
        self.assertNotIn(HIDDEN, hud)

    def test_realistic_keeps_a_marked_object_hidden_for_another_reason(self):
        # Hidden by the importer (port `invisible`, damage/debris clone) or by the user.
        hud = _Obj({PROP: True})
        hud.hide_render = True
        self.lm.sync_pilot_view_ui([hud], True)
        self.lm.sync_pilot_view_ui([hud], False)
        self.assertTrue(hud.hide_render)

    def test_game_match_twice_then_realistic_shows_it(self):
        hud = _Obj({PROP: True})
        self.lm.sync_pilot_view_ui([hud], True)
        self.lm.sync_pilot_view_ui([hud], True)
        self.lm.sync_pilot_view_ui([hud], False)
        self.assertFalse(hud.hide_render)

    def test_removed_mark_undoes_the_game_match_hide(self):
        hud = _Obj({PROP: True})
        self.lm.sync_pilot_view_ui([hud], True)
        self.lm.clear_pilot_view_mark(hud)  # a re-export dropped the tag
        self.assertFalse(hud.hide_render)
        self.assertNotIn(PROP, hud)
        self.assertNotIn(HIDDEN, hud)
        self.lm.sync_pilot_view_ui([hud], True)
        self.assertFalse(hud.hide_render)


if __name__ == "__main__":
    unittest.main()
