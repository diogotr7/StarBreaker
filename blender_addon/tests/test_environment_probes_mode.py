"""Environment probe pass in the Realistic lighting mode (WOR-1897): no fill, the last run undone.

The Game match fill itself (boxes, weights, hidden rooms, lamp MIS) renders in Cycles in
``test_environment_probe_blender.py``, which also switches the mode both ways.
"""

import importlib.util
from pathlib import Path
import sys
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch

RUNTIME = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime"
# runtime/constants.py imports mathutils; the identifiers are stored in saved files.
GAME_MATCH, REALISTIC, MODE_PROP = "GAME_MATCH", "REALISTIC", "starbreaker_lighting_mode"


def _load_environment_probes():
    """Load the real pass with its Blender-side imports stubbed."""
    package = ModuleType("sb_env_mode_runtime")
    package.__path__ = [str(RUNTIME)]
    importer = ModuleType(package.__name__ + ".importer")
    importer.__path__ = [str(RUNTIME / "importer")]
    constants = ModuleType(package.__name__ + ".constants")
    for name in ("ENV_PROBE_CUBE_CONVENTION", "ENV_PROBE_EQUIRECT_SIZE", "PROP_ENV_PROBE_HID_DIFFUSE",
                 "PROP_ENV_PROBE_HID_GLOSSY", "PROP_ENV_PROBE_ID", "PROP_ENV_PROBE_MIS_OFF", "PROP_ENV_PROBE_REPORT",
                 "PROP_ENV_PROBE_SOURCE", "PROP_ENV_PROBE_STATES", "SCENE_AXIS_CONVERSION"):
        setattr(constants, name, name)
    constants.LIGHTING_MODE_GAME_MATCH, constants.SCENE_LIGHTING_MODE_DEFAULT = GAME_MATCH, REALISTIC
    constants.SCENE_LIGHTING_MODE_PROP = MODE_PROP
    constants.SCENE_GAME_MATCH_FLAG_PROP = "starbreaker_game_match"
    stubs = {
        package.__name__ + ".env_probe_utils": ModuleType("epu"),
        package.__name__ + ".instance_glow": SimpleNamespace(state_glow=None),
        importer.__name__ + ".light_power": SimpleNamespace(affects_surfaces=None, is_ambient=None),
        importer.__name__ + ".environment_probe_nodes": SimpleNamespace(build_fill_material=None),
    }
    removed = []
    bpy = SimpleNamespace(data=SimpleNamespace(objects=SimpleNamespace(remove=removed.append)))
    modules = {package.__name__: package, importer.__name__: importer, constants.__name__: constants,
               "bpy": bpy, "mathutils": ModuleType("mathutils"), **stubs}
    with patch.dict(sys.modules, modules):
        spec = importlib.util.spec_from_file_location(importer.__name__ + ".environment_probes",
                                                      RUNTIME / "importer/environment_probes.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module, removed


class _Object(dict):
    __eq__ = object.__eq__
    __hash__ = object.__hash__

    def __init__(self, name, kind="MESH"):
        super().__init__()
        self.name, self.type = name, kind
        self.children_recursive = []
        self.material_slots = []
        self.data = None


class RealisticProbeTests(unittest.TestCase):
    def test_realistic_mode_removes_the_fill_and_gives_back_visibility_and_mis(self):
        module, removed = _load_environment_probes()
        root = _Object("package", "EMPTY")
        # The state a Game match run left: a box, a hidden room mesh, a light-sampled-only lamp.
        room = _Object("room")
        room.visible_diffuse = room.visible_glossy = False
        room[module.PROP_ENV_PROBE_HID_DIFFUSE] = room[module.PROP_ENV_PROBE_HID_GLOSSY] = True
        lamp = _Object("lamp", "LIGHT")
        lamp.data = SimpleNamespace(cycles=SimpleNamespace(use_multiple_importance_sampling=False))
        lamp[module.PROP_ENV_PROBE_MIS_OFF] = True
        box = _Object("env_probe_room")
        box[module.PROP_ENV_PROBE_ID] = "0:probe"
        root.children_recursive = [room, lamp, box]
        root[module.PROP_ENV_PROBE_REPORT] = "{}"

        class Importer(module.EnvironmentProbesMixin):
            pass

        importer = Importer()
        importer.package = SimpleNamespace(scene=SimpleNamespace(interiors=[SimpleNamespace(environment_probes=["probe"])]))
        importer.context = SimpleNamespace(scene=SimpleNamespace(**{MODE_PROP: REALISTIC}))
        self.assertEqual(importer.apply_environment_probes(root), [])
        self.assertEqual(removed, [box])
        self.assertTrue(room.visible_diffuse and room.visible_glossy)
        self.assertNotIn(module.PROP_ENV_PROBE_HID_DIFFUSE, room)
        self.assertTrue(lamp.data.cycles.use_multiple_importance_sampling)
        self.assertNotIn(module.PROP_ENV_PROBE_MIS_OFF, lamp)
        self.assertNotIn(module.PROP_ENV_PROBE_REPORT, root)

    def test_realistic_is_the_default(self):
        module, _ = _load_environment_probes()
        context = SimpleNamespace(scene=SimpleNamespace())  # the add-on setting not registered
        self.assertFalse(module.is_game_match(context))
        self.assertTrue(module.is_game_match(SimpleNamespace(scene=SimpleNamespace(**{MODE_PROP: GAME_MATCH}))))


if __name__ == "__main__":
    unittest.main()
