"""A new character asks for its whole outfit (WOR-2365), with `bpy` stubbed.

"New male" / "New female" / "Load .chf" can reuse a package that the export
root already holds. That package keeps the outfit it was first made with in
its `scene.json` (for example an undersuit worn then). A call with no outfit
request gets no outfit block and only the body slots back, so the scene kept
the old suit while the Armour section showed an empty Undersuit slot and
refused armour. The new-character call must ask for the outfit (`--outfit`):
the file's own outfit, so the scene, the slot rows and the result agree.
No process runs here.
"""

from __future__ import annotations

import importlib.util
import sys
import unittest
from pathlib import Path
from types import ModuleType, SimpleNamespace
from unittest.mock import MagicMock, patch

ADDON = Path(__file__).resolve().parents[1] / "starbreaker_addon"
CHARACTER = ADDON / "character"
PACKAGE = "starbreaker_addon.character"
SIBLINGS = ("armour", "armour_ops", "armour_scene", "body_shape_ops", "choices_export", "clips_ops",
            "face_panel", "operators", "picture", "scene_import", "slot_map", "source", "state",
            "cli_command", "cli_result")


def _load_panel():
    bpy = ModuleType("bpy")
    props = ModuleType("bpy.props")
    props.EnumProperty = props.StringProperty = lambda **kw: kw
    bpy.props = props
    bpy.types = SimpleNamespace(Operator=object, Panel=object, Context=object, Event=object,
                                Scene=object, UILayout=object)
    root = ModuleType("starbreaker_addon")
    root.__path__ = [str(ADDON)]
    package = ModuleType(PACKAGE)
    package.__path__ = [str(CHARACTER)]
    stubs = {"bpy": bpy, "bpy.props": props, root.__name__: root, PACKAGE: package}
    for name in SIBLINGS:
        stub = MagicMock(name=name)
        stubs[f"{PACKAGE}.{name}"] = stub
        setattr(package, name, stub)
    stubs[f"{PACKAGE}.cli_command"].GENDERS = ("male", "female")
    with patch.dict(sys.modules, stubs):
        spec = importlib.util.spec_from_file_location(f"{PACKAGE}.panel", CHARACTER / "panel.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


class NewCharacterOutfitTests(unittest.TestCase):
    def setUp(self):
        self.panel = _load_panel()
        self.panel.choices_export.choice_request.return_value = ({}, {})
        self.panel.operators.start_build.return_value = ""
        self.context = SimpleNamespace(scene=SimpleNamespace(name="syn_scene"))

    def _request(self):
        self.assertEqual(self.panel.operators.start_build.call_count, 1)
        return self.panel.operators.start_build.call_args.kwargs

    def test_load_chf_asks_for_the_file_outfit(self):
        self.panel._start(self.context, chf="syn_face.chf")
        request = self._request()
        self.assertEqual(request["chf"], "syn_face.chf")
        self.assertTrue(request.get("outfit"), "a reused package must be put back in the file's outfit")
        self.assertFalse(request.get("wear"), "the file's outfit: nothing extra to wear")

    def test_new_character_asks_for_the_default_outfit(self):
        self.panel._start(self.context, gender="male")
        self.assertTrue(self._request().get("outfit"))


if __name__ == "__main__":
    unittest.main()
