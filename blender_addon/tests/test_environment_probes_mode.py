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
    constants.PILOT_VIEW_OWNER_TAGS, constants.PROP_UI_PILOT_VIEW_ONLY = frozenset(), "PROP_UI_PILOT_VIEW_ONLY"
    constants.PROP_UI_PILOT_VIEW_HIDDEN = "PROP_UI_PILOT_VIEW_HIDDEN"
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

    def test_package_meshes_inside_a_box_are_hidden_not_only_the_container(self):
        """WOR-1974: the ship's seats and loadout items sit beside the interior container, not
        under it, and the engine has no bounce from them either: a package mesh that lies inside
        a box is hidden too. A container mesh that reaches a box is hidden.
        WOR-2121: the hull, which only reaches a box, is hidden from diffuse rays too: it stood
        between the 400i bridge console and its box (0.3x the game). Rays from outside that pass
        it get nothing from a box since WOR-1956 links each area box to its room's meshes."""
        module, _ = _load_environment_probes()
        anchor = _Object("interior", "EMPTY")
        wall, seat, hull, far = _Object("wall"), _Object("seat"), _Object("hull"), _Object("far")
        for obj in (wall, seat, hull, far):
            obj.visible_diffuse = obj.visible_glossy = True
        anchor.children_recursive = [wall]
        objects = [_Object("package", "EMPTY"), anchor, wall, seat, hull, far]
        module._world_aabb = lambda obj: (obj.name, obj.name)
        module.epu.aabbs_overlap = lambda low, high, box_low, box_high: low != "far"
        hidden = module.EnvironmentProbesMixin._hide_rooms_from_probe_rays([anchor], objects, [(0, 1)])
        self.assertEqual(hidden, 3)
        self.assertFalse(wall.visible_diffuse or wall.visible_glossy)
        self.assertTrue(wall[module.PROP_ENV_PROBE_HID_DIFFUSE] and wall[module.PROP_ENV_PROBE_HID_GLOSSY])
        # WOR-2041: the seat is hidden from diffuse rays only. The engine's screen-space reflection
        # shows it in the cockpit's metal (Hyun deep-space cockpit 0.72 -> 0.82 of the game).
        self.assertFalse(seat.visible_diffuse)
        self.assertTrue(seat.visible_glossy)
        self.assertTrue(seat[module.PROP_ENV_PROBE_HID_DIFFUSE])
        self.assertNotIn(module.PROP_ENV_PROBE_HID_GLOSSY, seat)
        self.assertFalse(hull.visible_diffuse)
        self.assertTrue(hull.visible_glossy)
        self.assertTrue(far.visible_diffuse and far.visible_glossy)
        self.assertNotIn(module.PROP_ENV_PROBE_HID_DIFFUSE, far)

    def test_container_mesh_that_only_reaches_a_box_is_hidden(self):
        module, _ = _load_environment_probes()
        anchor = _Object("interior", "EMPTY")
        wall = _Object("wall")
        wall.visible_diffuse = wall.visible_glossy = True
        anchor.children_recursive = [wall]
        module._world_aabb = lambda obj: (obj.name, obj.name)
        module.epu.aabbs_overlap = lambda *args: True
        self.assertEqual(module.EnvironmentProbesMixin._hide_rooms_from_probe_rays([anchor], [anchor, wall], [(0, 1)]), 1)

    def test_realistic_is_the_default(self):
        module, _ = _load_environment_probes()
        context = SimpleNamespace(scene=SimpleNamespace())  # the add-on setting not registered
        self.assertFalse(module.is_game_match(context))
        self.assertTrue(module.is_game_match(SimpleNamespace(scene=SimpleNamespace(**{MODE_PROP: GAME_MATCH}))))


if __name__ == "__main__":
    unittest.main()
