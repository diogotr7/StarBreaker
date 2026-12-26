"""Area-light refresh: authored shadows through exported lamp parents (Game match); Realistic mode (WOR-1897)."""

import importlib.util
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import ModuleType, SimpleNamespace
import unittest
from unittest.mock import patch

from starbreaker_addon.manifest import SceneManifest

# The lighting mode setting (runtime/constants.py imports mathutils, so not loaded here). The
# identifiers are stored in saved files: they do not change.
LIGHTING = SimpleNamespace(
    LIGHTING_MODE_GAME_MATCH="GAME_MATCH", LIGHTING_MODE_REALISTIC="REALISTIC",
    SCENE_LIGHTING_MODE_DEFAULT="REALISTIC", SCENE_LIGHTING_MODE_PROP="starbreaker_lighting_mode",
    SCENE_GAME_MATCH_FLAG_PROP="starbreaker_game_match")

RUNTIME = Path(__file__).resolve().parents[1] / "starbreaker_addon/runtime"
BLENDER = os.environ.get("BLENDER_BIN") or shutil.which("blender")


def _load_area_lights():
    """Load the real pass without importing Blender's runtime package."""
    package = ModuleType("sb_area_test_runtime")
    package.__path__ = [str(RUNTIME)]
    importer = ModuleType("sb_area_test_runtime.importer")
    importer.__path__ = [str(RUNTIME / "importer")]
    constants = ModuleType("sb_area_test_runtime.constants")
    for name in ("PROP_AREA_EMPTY_RECEIVER", "PROP_AREA_LIGHT_REPORT", "PROP_AREA_LIGHT_ROOM", "PROP_AREA_RECEIVERS",
                 "PROP_ENV_PROBE_ID", "PROP_ENV_PROBE_SOURCE", "PROP_SOURCE_NODE_NAME", "SCENE_AXIS_CONVERSION",
                 "PROP_PAINT_BLOCKERS", "PROP_PAINT_BLOCKER_PREFIX"):
        setattr(constants, name, name)
    for name in ("LIGHTING_MODE_GAME_MATCH", "SCENE_LIGHTING_MODE_DEFAULT", "SCENE_LIGHTING_MODE_PROP",
                 "SCENE_GAME_MATCH_FLAG_PROP"):
        setattr(constants, name, getattr(LIGHTING, name))
    constants.PILOT_VIEW_OWNER_TAGS, constants.PROP_UI_PILOT_VIEW_ONLY = frozenset(), "PROP_UI_PILOT_VIEW_ONLY"
    constants.PROP_UI_PILOT_VIEW_HIDDEN = "PROP_UI_PILOT_VIEW_HIDDEN"
    bpy = SimpleNamespace(data=SimpleNamespace(collections=[]))
    modules = {package.__name__: package, importer.__name__: importer,
               constants.__name__: constants, "bpy": bpy, "mathutils": ModuleType("mathutils")}
    with patch.dict(sys.modules, modules):
        spec = importlib.util.spec_from_file_location(
            importer.__name__ + ".area_lights", RUNTIME / "importer/area_lights.py")
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
    return module


class _Object(dict):
    __eq__ = object.__eq__
    __hash__ = object.__hash__

    def __init__(self, name, kind="EMPTY", parent=None):
        super().__init__()
        self.name, self.type, self.parent = name, kind, parent
        self.children_recursive = []
        self.visible_glossy, self.hide_render = True, False

    def __bool__(self):
        return True


class _LampData(dict):
    """Light data: an ID that holds custom properties (``lamp_game_terms`` reads the specular copy mark)."""

    def __init__(self, use_shadow):
        super().__init__()
        self.use_shadow, self.node_tree = use_shadow, None


def _context(mode):
    return SimpleNamespace(scene=SimpleNamespace(**{LIGHTING.SCENE_LIGHTING_MODE_PROP: mode}))


class AreaLightRefreshTests(unittest.TestCase):
    def test_entity_lamp_under_interior_anchor_gets_its_authored_shadow(self):
        module = _load_area_lights()
        scene = SceneManifest.from_value({
            "root_entity": {"lights": [{"name": "navigation", "shadow_casting": False}]},
            "interiors": [{"name": "container", "lights": [{"name": "ceiling", "shadow_casting": True}]}],
        })
        root = _Object("package")
        anchor = _Object("interior", parent=root)
        helper = _Object("helper", parent=anchor)
        lamps = []
        for name in ("navigation", "ceiling"):
            lamp = _Object(name + ".001", "LIGHT", helper)
            lamp[module.PROP_SOURCE_NODE_NAME] = name
            lamp.data = _LampData(use_shadow=True)
            lamps.append(lamp)
        root.children_recursive = [anchor, helper, *lamps]

        class Importer(module.AreaLightsMixin):
            def _interior_anchor(self, objects, index, interior):
                return anchor

        importer = Importer()
        importer.package_root = root
        importer.package = SimpleNamespace(scene=scene)
        importer.context = _context(LIGHTING.LIGHTING_MODE_GAME_MATCH)
        report = importer.apply_area_lights()
        self.assertFalse(lamps[0].data.use_shadow)
        self.assertTrue(lamps[1].data.use_shadow)
        self.assertEqual((report["shadow_on"], report["shadow_off"]), (1, 1))

    def test_realistic_mode_unlinks_lamps_and_turns_every_shadow_on(self):
        module = _load_area_lights()
        scene = SceneManifest.from_value({
            "interiors": [{"name": "container", "lights": [{"name": "ceiling", "shadow_casting": False}]}],
        })
        root = _Object("package")
        lamp = _Object("ceiling", "LIGHT", root)
        lamp[module.PROP_SOURCE_NODE_NAME] = "ceiling"
        lamp.data = _LampData(use_shadow=False)
        # The state a Game match run left: the lamp linked to a receiver set of this package.
        receivers = _Object("SB Area container/room")
        receivers[module.PROP_AREA_RECEIVERS] = root
        lamp.light_linking = SimpleNamespace(receiver_collection=receivers)
        lamp[module.PROP_AREA_LIGHT_ROOM] = "0/room"
        root.children_recursive = [lamp]
        module.bpy.data.collections[:] = [receivers]

        class Importer(module.AreaLightsMixin):
            def _interior_anchor(self, objects, index, interior):
                return None

        importer = Importer()
        importer.package_root = root
        importer.package = SimpleNamespace(scene=scene)
        importer.context = _context(LIGHTING.LIGHTING_MODE_REALISTIC)
        report = importer.apply_area_lights()
        self.assertTrue(lamp.data.use_shadow)
        self.assertIsNone(lamp.light_linking.receiver_collection)
        self.assertNotIn(module.PROP_AREA_LIGHT_ROOM, lamp)
        self.assertEqual(module.bpy.data.collections, [])
        self.assertEqual(report["lighting_mode"], LIGHTING.LIGHTING_MODE_REALISTIC)
        self.assertEqual((report["shadow_on"], report["shadow_off"], report["lamps_linked"]), (1, 0, 0))

    def test_default_mode_is_realistic(self):
        module = _load_area_lights()
        root = _Object("package")
        lamp = _Object("lamp", "LIGHT", root)
        lamp.data = _LampData(use_shadow=False)
        root.children_recursive = [lamp]
        importer = module.AreaLightsMixin()
        importer.package_root = root
        importer.package = SimpleNamespace(scene=SceneManifest.from_value({}))
        importer.context = SimpleNamespace(scene=SimpleNamespace())  # the add-on setting not registered
        self.assertEqual(importer.apply_area_lights()["lighting_mode"], LIGHTING.LIGHTING_MODE_REALISTIC)
        self.assertTrue(lamp.data.use_shadow)


@unittest.skipUnless(BLENDER and Path(BLENDER).is_file(), "requires Blender (set BLENDER_BIN)")
class AreaLightCyclesTests(unittest.TestCase):
    def test_empty_room_lamp_does_not_light_other_meshes(self):
        self._run_probe("empty")

    def test_missing_room_data_keeps_shadows_and_excludes_unrelated_geometry(self):
        self._run_probe("missing")

    def test_repeated_room_placements_have_independent_receivers(self):
        self._run_probe("placements")

    def test_package_replacement_removes_receivers_and_empty_markers(self):
        self._run_probe("replace")

    def test_lighting_mode_switch_restores_linking_and_shadows(self):
        self._run_probe("mode")

    def test_realistic_shadow_exceptions_are_local_to_each_non_shadow_lamp(self):
        self._run_probe("buried")

    def test_area_only_probe_box_lights_only_its_room(self):
        self._run_probe("probe_box")

    def test_receiver_sets_stay_within_cycles_light_linking_limit(self):
        self._run_probe("limit")

    def _run_probe(self, scenario):
        probe = Path(__file__).with_name("area_lights_blender_probe.py")
        with tempfile.TemporaryDirectory() as directory:
            run = subprocess.run(
                [BLENDER, "-b", "--factory-startup", "--threads", "2", "--python-exit-code", "1",
                 "--python", str(probe), "--", directory, scenario],
                capture_output=True, text=True, timeout=90,
            )
        self.assertEqual(run.returncode, 0, run.stdout[-3000:] + run.stderr[-3000:])
        # Past its limit Cycles drops sets silently except for this console line.
        self.assertNotIn("Maximum number of light linking", run.stdout + run.stderr)


if __name__ == "__main__":
    unittest.main()
